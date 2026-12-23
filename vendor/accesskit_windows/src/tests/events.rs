// zgx patch: what a UI Automation client hears as one view replaces another:
// everything but text changes of most elements that came, and of any that went.

use accesskit::{Action, ActivationHandler, Live, Node, NodeId, Role, Tree, TreeId, TreeUpdate};
use std::{collections::HashSet, time::Instant};

use super::{simple::NullActionHandler, *};

const WINDOW: NodeId = NodeId(0);
const BUTTON: NodeId = NodeId(1);
const TITLE: NodeId = NodeId(2);
const STATUS: NodeId = NodeId(3);
const LIST: NodeId = NodeId(4);
const DIALOG: NodeId = NodeId(7);
const FILTER: NodeId = NodeId(8);
const ROWS: u64 = 60;

fn text(id: NodeId, value: &str, nodes: &mut Vec<(NodeId, Node)>) -> Node {
    let run = NodeId(id.0 + 1000);
    let mut provider = Node::new(Role::TextRun);
    provider.set_value(value);
    provider.set_character_lengths(vec![1; value.len()]);
    nodes.push((run, provider));
    let mut node = Node::new(Role::Label);
    node.set_value(value);
    node.set_children(vec![run]);
    node
}

fn field(id: NodeId, label: &str, nodes: &mut Vec<(NodeId, Node)>) -> Node {
    let runs = text(id, "Filled", nodes);
    let mut node = Node::new(Role::TextInput);
    node.set_label(label);
    node.set_value("Filled");
    node.set_children(runs.children().to_vec());
    node
}

/// The first view, or the second: other rows, a title and a status that say
/// something else, the other option chosen, and a dialog with the focus.
fn view(second: bool) -> TreeUpdate {
    let mut nodes = Vec::new();
    let mut root = Node::new(Role::Window);
    let mut children = vec![BUTTON, TITLE, STATUS, LIST];
    let mut button = Node::new(Role::Button);
    button.set_label("Button");
    button.add_action(Action::Focus);
    nodes.push((BUTTON, button));
    let title = text(
        TITLE,
        if second { "Title 2" } else { "Title 1" },
        &mut nodes,
    );
    nodes.push((TITLE, title));
    let mut status = text(STATUS, if second { "Saved" } else { "Saving" }, &mut nodes);
    status.set_live(Live::Polite);
    nodes.push((STATUS, status));
    let mut list = Node::new(Role::ListBox);
    list.set_children(vec![NodeId(5), NodeId(6)]);
    nodes.push((LIST, list));
    for (id, name, selected) in [(5, "Option 1", !second), (6, "Option 2", second)] {
        let mut option = Node::new(Role::ListBoxOption);
        option.set_label(name);
        option.set_selected(selected);
        nodes.push((NodeId(id), option));
    }
    for row in 0..ROWS {
        let id = NodeId(if second { 200 } else { 100 } + row);
        let label = text(id, &format!("Row {}", id.0), &mut nodes);
        nodes.push((id, label));
        children.push(id);
    }
    if second {
        let mut dialog = Node::new(Role::Dialog);
        dialog.set_label("Dialog");
        dialog.add_action(Action::Focus);
        nodes.push((DIALOG, dialog));
        children.push(DIALOG);
        // A field among more new texts than raise a change.
        let field = field(FILTER, "Filter", &mut nodes);
        nodes.push((FILTER, field));
        children.push(FILTER);
    }
    root.set_children(children);
    nodes.push((WINDOW, root));
    TreeUpdate {
        nodes,
        tree: Some(Tree::new(WINDOW)),
        tree_id: TreeId::ROOT,
        focus: if second { DIALOG } else { BUTTON },
    }
}

/// The second view with its first row made again, as a paragraph is when its
/// formatting changes, and a live text and a filled field that are new.
fn few_new_texts() -> TreeUpdate {
    let mut update = view(true);
    let (_, root) = update.nodes.last_mut().unwrap();
    let mut children = root.children().to_vec();
    children.retain(|id| *id != NodeId(200));
    children.extend([NodeId(300), NodeId(301), NodeId(302)]);
    root.set_children(children);
    update
        .nodes
        .retain(|(id, _)| ![NodeId(200), NodeId(1200)].contains(id));
    let again = text(NodeId(300), "Made again", &mut update.nodes);
    let mut alert = text(NodeId(301), "Alert", &mut update.nodes);
    alert.set_live(Live::Assertive);
    let field = field(NodeId(302), "Field", &mut update.nodes);
    update.nodes.extend([
        (NodeId(300), again),
        (NodeId(301), alert),
        (NodeId(302), field),
    ]);
    update
}

struct FirstView;

impl ActivationHandler for FirstView {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(view(false))
    }
}

/// What the client hears: the event or property, and the sender's name.
type Heard = Arc<Mutex<Vec<(i32, String)>>>;

#[implement(
    Windows::Win32::UI::Accessibility::IUIAutomationEventHandler,
    Windows::Win32::UI::Accessibility::IUIAutomationPropertyChangedEventHandler
)]
struct Listener(Heard);
static_assertions::assert_impl_all!(Listener: Send, Sync);

impl Listener {
    fn hear(&self, id: i32, sender: Ref<IUIAutomationElement>) -> Result<()> {
        let name = unsafe { sender.ok()?.CachedName() }?.to_string();
        self.0.lock().unwrap().push((id, name));
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IUIAutomationEventHandler_Impl for Listener_Impl {
    fn HandleAutomationEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
        event_id: UIA_EVENT_ID,
    ) -> Result<()> {
        self.hear(event_id.0, sender)
    }
}

#[allow(non_snake_case)]
impl IUIAutomationPropertyChangedEventHandler_Impl for Listener_Impl {
    fn HandlePropertyChangedEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
        property_id: UIA_PROPERTY_ID,
        _new_value: &windows::Win32::System::Variant::VARIANT,
    ) -> Result<()> {
        self.hear(property_id.0, sender)
    }
}

#[test]
fn a_client_hears_what_changed_as_one_view_replaces_another() -> Result<()> {
    super::scope("Events test", FirstView, NullActionHandler, |s| {
        let heard = Heard::default();
        let (focused, focus) = FocusEventHandler::new();
        let events = [
            UIA_Text_TextChangedEventId,
            UIA_LiveRegionChangedEventId,
            UIA_Window_WindowOpenedEventId,
            UIA_SelectionItem_ElementSelectedEventId,
        ];
        let properties = [UIA_NamePropertyId, UIA_SelectionItemIsSelectedPropertyId];
        unsafe {
            let window = s.uia.ElementFromHandle(s.window.0)?;
            let cache = s.uia.CreateCacheRequest()?;
            cache.AddProperty(UIA_NamePropertyId)?;
            let listener = Listener(Arc::clone(&heard)).into_object();
            let events_to: IUIAutomationEventHandler = listener.to_interface();
            for event in events {
                s.uia.AddAutomationEventHandler(
                    event,
                    &window,
                    TreeScope_Subtree,
                    &cache,
                    &events_to,
                )?;
            }
            s.uia.AddPropertyChangedEventHandlerNativeArray(
                &window,
                TreeScope_Subtree,
                &cache,
                &listener.to_interface::<IUIAutomationPropertyChangedEventHandler>(),
                &properties,
            )?;
            s.uia.AddFocusChangedEventHandler(None, &focused)?;
        }
        // The window as if in front, wherever the test runs: the focus moves.
        unsafe { SendMessageW(s.window.0, WM_SETFOCUS, None, None) };
        focus.wait(|element| unsafe { element.CurrentName() }.unwrap() == "Button");
        s.update(view(true));
        focus.wait(|element| unsafe { element.CurrentName() }.unwrap() == "Dialog");
        s.update(few_new_texts());
        // A last change, heard after all of the update's.
        let mut last = few_new_texts();
        let mut nodes = Vec::new();
        let title = text(TITLE, "Last", &mut nodes);
        nodes.push((TITLE, title));
        last.nodes = nodes;
        s.update(last);
        let named = |id: i32, name: &str| (id, name.to_string());
        let end = named(UIA_NamePropertyId.0, "Last");
        let until = Instant::now() + DEFAULT_TIMEOUT;
        while !heard.lock().unwrap().contains(&end) {
            assert!(Instant::now() < until, "{:?}", heard.lock().unwrap());
            thread::sleep(Duration::from_millis(10));
        }
        unsafe { s.uia.RemoveAllEventHandlers() }?;
        let heard = heard.lock().unwrap();
        for event in [
            named(UIA_Text_TextChangedEventId.0, "Title 2"),
            named(UIA_Text_TextChangedEventId.0, "Saved"),
            named(UIA_Text_TextChangedEventId.0, "Filter"),
            named(UIA_Text_TextChangedEventId.0, "Made again"),
            named(UIA_Text_TextChangedEventId.0, "Alert"),
            named(UIA_Text_TextChangedEventId.0, "Field"),
            named(UIA_LiveRegionChangedEventId.0, "Alert"),
            named(UIA_NamePropertyId.0, "Title 2"),
            named(UIA_LiveRegionChangedEventId.0, "Saved"),
            named(UIA_Window_WindowOpenedEventId.0, "Dialog"),
            named(UIA_SelectionItem_ElementSelectedEventId.0, "Option 2"),
            named(UIA_SelectionItemIsSelectedPropertyId.0, "Option 1"),
            named(UIA_SelectionItemIsSelectedPropertyId.0, "Option 2"),
        ] {
            assert!(heard.contains(&event), "{event:?} in {heard:?}");
        }
        // A few of the rows that came. (By sender, not by count: UIA hands
        // some events to a client twice.)
        let rows: HashSet<_> = heard
            .iter()
            .filter(|(id, name)| {
                *id == UIA_Text_TextChangedEventId.0
                    && ![
                        "Title 2",
                        "Saved",
                        "Filter",
                        "Made again",
                        "Alert",
                        "Field",
                        "Last",
                    ]
                    .contains(&name.as_str())
            })
            .map(|(_, name)| name)
            .collect();
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert!(
            rows.iter().all(|name| name.starts_with("Row 2")),
            "{rows:?}"
        );
        // And the tree a client reads is the second view.
        let window = unsafe { s.uia.ElementFromHandle(s.window.0) }?;
        let all = unsafe { window.FindAll(TreeScope_Children, &s.uia.CreateTrueCondition()?) }?;
        let names: Vec<_> = (0..unsafe { all.Length() }?)
            .map(|i| {
                unsafe { all.GetElement(i).unwrap().CurrentName() }
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names.iter().filter(|name| name.starts_with("Row ")).count(),
            ROWS as usize - 1
        );
        assert!(names.iter().any(|name| name == "Dialog"), "{names:?}");
        Ok(())
    })
}
