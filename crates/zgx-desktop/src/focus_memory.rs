//! Native activation is independent from the retained UI's logical focus.
use zgx::{input::InputEvent, scene::NodeId, widgets::Ui};

#[derive(Default)]
pub(crate) struct FocusMemory {
    remembered: Option<NodeId>,
    inactive: bool,
}
impl FocusMemory {
    pub(crate) fn deactivate(&mut self, ui: &Ui) {
        self.deactivate_with(ui, true);
    }
    /// `deactivate`, but a press held goes on: the keyboard went to one of
    /// the window's own native views (a web page taking focus as its tab is
    /// selected) while the pointer is still the window's.
    pub(crate) fn deactivate_keeping_pointer(&mut self, ui: &Ui) {
        self.deactivate_with(ui, false);
    }
    fn deactivate_with(&mut self, ui: &Ui, cancel_pointer: bool) {
        if self.inactive {
            return;
        }
        self.inactive = true;
        self.remembered = ui.input.focused();
        ui.scene.borrow_mut().prepare_layout();
        if cancel_pointer {
            ui.input.dispatch(&ui.scene, InputEvent::PointerCancel);
            ui.input.dispatch(&ui.scene, InputEvent::Blur);
        } else {
            ui.input.blur_keeping_pointer(&ui.scene);
        }
    }
    pub(crate) fn activate(&mut self, ui: &Ui) {
        if !self.inactive {
            return;
        }
        self.inactive = false;
        let remembered = self.remembered.take();
        let target = ui.input.focused().or(remembered).filter(|node| {
            let scene = ui.scene.borrow();
            scene.contains(*node) && ui.input.is_enabled(&scene, *node)
        });
        if let Some(node) = target {
            if ui.input.focused() == Some(node) {
                ui.input.dispatch_to(&ui.scene, node, InputEvent::Focus);
            } else {
                ui.input.focus(&ui.scene, Some(node));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    fn focused_button(ui: &mut Ui) -> NodeId {
        let node = ui.button(ui.root(), "Focus target", 120., || {});
        assert!(ui.input.focus(&ui.scene, Some(node)));
        node
    }
    #[test]
    fn repeated_deactivation_preserves_focus_and_sends_blur_once() {
        let mut ui = Ui::new(320., 200.);
        let node = focused_button(&mut ui);
        let blurs = Rc::new(Cell::new(0));
        let count = blurs.clone();
        ui.on_event(node, true, move |event| {
            if matches!(event.event, InputEvent::Blur) {
                count.set(count.get() + 1);
            }
        });
        let mut memory = FocusMemory::default();
        memory.deactivate(&ui);
        // Focus may be cleared independently by a native/platform transition.
        ui.input.focus(&ui.scene, None);
        let before = blurs.get();
        memory.deactivate(&ui);
        assert_eq!(blurs.get(), before);
        memory.activate(&ui);
        assert_eq!(ui.input.focused(), Some(node));
        assert_eq!(before, 2); // Native blur, then explicit logical focus clearing.
    }
    #[test]
    fn deactivation_cancels_pressed_controls_before_blurring() {
        use zgx::input::PointerButton;
        let mut ui = Ui::new(320., 200.);
        let clicks = Rc::new(Cell::new(0));
        let count = clicks.clone();
        ui.button(ui.root(), "Click", 120., move || count.set(count.get() + 1));
        ui.dispatch(InputEvent::PointerDown {
            x: 5.,
            y: 5.,
            button: PointerButton::Primary,
        });
        let mut memory = FocusMemory::default();
        memory.deactivate(&ui);
        memory.activate(&ui);
        ui.dispatch(InputEvent::PointerUp {
            x: 5.,
            y: 5.,
            button: PointerButton::Primary,
        });
        assert_eq!(clicks.get(), 0);
    }
    #[test]
    fn a_press_goes_on_when_only_the_keyboard_leaves() {
        use zgx::input::PointerButton;
        let mut ui = Ui::new(320., 200.);
        let node = ui.button(ui.root(), "Slide", 120., || {});
        let releases = Rc::new(Cell::new(0));
        let count = releases.clone();
        ui.on_event(node, true, move |event| match event.event {
            InputEvent::PointerDown { .. } => event.capture_pointer(),
            InputEvent::PointerUp { .. } => count.set(count.get() + 1),
            _ => {}
        });
        ui.dispatch(InputEvent::PointerDown {
            x: 5.,
            y: 5.,
            button: PointerButton::Primary,
        });
        assert_eq!(ui.input.captured(), Some(node));
        let mut memory = FocusMemory::default();
        memory.deactivate_keeping_pointer(&ui);
        // The press still has the pointer, wherever it goes: let go away
        // from the node, the node hears it.
        assert_eq!(ui.input.captured(), Some(node));
        ui.dispatch(InputEvent::PointerUp {
            x: 300.,
            y: 190.,
            button: PointerButton::Primary,
        });
        assert_eq!(releases.get(), 1);
        assert_eq!(ui.input.captured(), None);
    }
    #[test]
    fn removed_or_disabled_targets_are_not_restored() {
        for remove in [false, true] {
            let mut ui = Ui::new(320., 200.);
            let node = focused_button(&mut ui);
            let mut memory = FocusMemory::default();
            memory.deactivate(&ui);
            if remove {
                ui.remove(node);
            } else {
                ui.set_disabled(node, true);
            }
            memory.activate(&ui);
            assert_ne!(ui.input.focused(), Some(node));
            assert!(memory.remembered.is_none());
        }
    }
    #[test]
    fn activation_consumes_memory_and_does_not_replay_focus() {
        let mut ui = Ui::new(320., 200.);
        let node = focused_button(&mut ui);
        let focuses = Rc::new(Cell::new(0));
        let count = focuses.clone();
        ui.on_event(node, true, move |event| {
            if matches!(event.event, InputEvent::Focus) {
                count.set(count.get() + 1);
            }
        });
        let mut memory = FocusMemory::default();
        memory.deactivate(&ui);
        memory.activate(&ui);
        assert_eq!(focuses.get(), 1);
        assert!(memory.remembered.is_none());
        ui.input.focus(&ui.scene, None);
        memory.activate(&ui);
        assert_eq!(ui.input.focused(), None);
        assert_eq!(focuses.get(), 1);
        memory.deactivate(&ui);
        memory.activate(&ui);
        assert_eq!(ui.input.focused(), None);
    }
}
