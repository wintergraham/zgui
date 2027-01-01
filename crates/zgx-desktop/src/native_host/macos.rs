//! AppKit views and layers for a window's native views.
//!
//! The window's content view (winit's, flipped, its layer showing the base
//! plane) holds, in this order from the bottom:
//!
//! - per native view, in paint order, a stack of nested full-window "cut"
//!   views, each masking what it holds to one shape: the node's rectangular
//!   clip, then each rounded clip (its own corners first). The innermost holds
//!   the native view at the node's frame. Cut views never move: moving a
//!   `WKWebView`'s host while WebKit updates its remote layer tree can show
//!   the old origin with the new size (comet-native's finding);
//! - per overlay node with a backdrop blur, cuts for its ancestors' clips
//!   holding a `CABackdropLayer` view shaped to the node, blurring the
//!   composited layers under it (pages included: a within-window
//!   `NSVisualEffectView` may use a cached image without them);
//! - the overlay view, hosting the overlay plane's layer at the overlay
//!   paint's box;
//! - the drag shield (`DragShield`), the destination of a drag of the app's
//!   AppKit carries, handing it on to a page only where the page shows.
//!
//! Only the outermost cut of each native view routes hit testing: it answers
//! for its node where `PlaneSplit::route` sends input there, so zgx gets
//! every point where it draws over a page or has an interactive node in front.
//!
//! Layer frames are placed in each owner layer's effective orientation:
//! `geometryFlipped` is relative to the superlayer (AppKit sets it to keep
//! layer-backed views' layers upright), so a layer's space is top-down when
//! an odd number of it and its superlayers are flipped. Cuts recheck it
//! every frame (AppKit may settle it after a view first shows).
use super::{ClipMode, Shape, clip_mode, hide_idle_overlay_views, no_overlay_plane, page_opaque, shapes, webkit};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
    sel,
};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSPasteboardTypeFileURL, NSPasteboardTypePNG,
    NSPasteboardTypeString, NSPasteboardTypeTIFF, NSPasteboardTypeURL, NSView,
    NSWindowOrderingMode,
};
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGMutablePath};
use objc2_foundation::{
    NSAlignmentOptions, NSArray, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSUInteger,
};
use objc2_quartz_core::{CAGradientLayer, CALayer, CAShapeLayer, CATransaction};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    rc::{Rc, Weak},
};
use zgx::{
    input::InputDispatcher,
    native_view::{
        BackdropPlacement, NativeContent, NativePlacement, NativeViews, PageReport, PlaneSplit,
        PointerRoute, PointerStep,
    },
    scene::{NodeId, Rect, Scene},
    widgets::Ui,
};

/// Core Animation `CACornerMask` bits (`QuartzCore/CALayer.h`).
const CA_MIN_X_MIN_Y: usize = 1 << 0;
const CA_MAX_X_MIN_Y: usize = 1 << 1;
const CA_MIN_X_MAX_Y: usize = 1 << 2;
const CA_MAX_X_MAX_Y: usize = 1 << 3;
const CA_ALL_CORNERS: usize = CA_MIN_X_MIN_Y | CA_MAX_X_MIN_Y | CA_MIN_X_MAX_Y | CA_MAX_X_MAX_Y;

/// If every non-zero corner radius in `radii` (`[tl, tr, br, bl]` in top-down space) has
/// the same value `r`, returns `Some((r, CACornerMask))` for a layer with orientation `top_down`.
fn uniform_corner_mask(radii: [f32; 4], top_down: bool) -> Option<(f32, usize)> {
    let mut radius: Option<f32> = None;
    for r in radii {
        if r > 0.01 {
            match radius {
                None => radius = Some(r),
                Some(first) if (r - first).abs() <= 0.01 => {}
                Some(_) => return None,
            }
        }
    }
    let Some(r) = radius else {
        return Some((0., CA_ALL_CORNERS));
    };
    let bits = if top_down {
        [CA_MIN_X_MIN_Y, CA_MAX_X_MIN_Y, CA_MAX_X_MAX_Y, CA_MIN_X_MAX_Y]
    } else {
        [CA_MIN_X_MAX_Y, CA_MAX_X_MAX_Y, CA_MAX_X_MIN_Y, CA_MIN_X_MIN_Y]
    };
    let mut mask = 0usize;
    for (val, bit) in radii.into_iter().zip(bits) {
        if val > 0.01 {
            mask |= bit;
        }
    }
    Some((r, mask))
}

/// If the non-zero radii in `radii` (`[tl, tr, br, bl]` in top-down space) take
/// exactly two distinct values (e.g. `[10, 10, 15, 15]` with a hidden navbar or
/// `[10, 10, 10, 15]` in split view), returns `Some(((r1, mask1), (r2, mask2)))` so
/// two nested layers can clip both radii natively without any `CALayer.mask` or
/// `CAShapeLayer`.
fn two_radius_corner_masks(radii: [f32; 4], top_down: bool) -> Option<((f32, usize), (f32, usize))> {
    let bits = if top_down {
        [CA_MIN_X_MIN_Y, CA_MAX_X_MIN_Y, CA_MAX_X_MAX_Y, CA_MIN_X_MAX_Y]
    } else {
        [CA_MIN_X_MAX_Y, CA_MAX_X_MAX_Y, CA_MAX_X_MIN_Y, CA_MIN_X_MIN_Y]
    };
    let mut first: Option<(f32, usize)> = None;
    let mut second: Option<(f32, usize)> = None;
    for (r, bit) in radii.into_iter().zip(bits) {
        if r <= 0.01 {
            continue;
        }
        if let Some((r1, m1)) = &mut first
            && (r - *r1).abs() <= 0.01
        {
            *m1 |= bit;
        } else if first.is_none() {
            first = Some((r, bit));
        } else if let Some((r2, m2)) = &mut second
            && (r - *r2).abs() <= 0.01
        {
            *m2 |= bit;
        } else if second.is_none() {
            second = Some((r, bit));
        } else {
            return None;
        }
    }
    Some((first?, second?))
}

fn rect_close(a: Rect, b: Rect) -> bool {
    // A partial point can cover a whole pixel on a Retina display.
    const EPS: f32 = 0.01;
    (a.x - b.x).abs() <= EPS
        && (a.y - b.y).abs() <= EPS
        && (a.width - b.width).abs() <= EPS
        && (a.height - b.height).abs() <= EPS
}

/// Count of `Cut::cut` mask mutations (for `ZGX_GPU_DIAG=1`).
static CUT_MUTATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) fn cut_mutations() -> u64 {
    CUT_MUTATIONS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Cut levels around a native view: its rectangular clip, its own corners
/// and its two nearest rounded clipping ancestors (`RoundedClip`).
const NATIVE_CUTS: usize = 4;
/// Around a backdrop: its ancestors' rectangle and two rounded clips (its
/// own corners are its layer's).
const BACKDROP_CUTS: usize = 3;

thread_local! {
    /// Each window's router, by its content view: native views hand zgx
    /// the input they do not use.
    static ROUTERS: RefCell<Vec<(usize, Weak<Router>)>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    /// Each window's drag shield (`DragShield`).
    static SHIELDS: RefCell<Vec<Retained<DragShield>>> = const { RefCell::new(Vec::new()) };
}

/// What AppKit's hit testing finds at screen point `point` (AppKit's, y
/// up) in the front-most window there: `None` when that is no window of the
/// app's, else whether it lands in a native view (a page). A drag of the
/// app's handed to AppKit drops only on those inside the app
/// (`native_drag`); its cut views hit test by what shows meanwhile.
pub(crate) fn native_view_at(mtm: MainThreadMarker, point: NSPoint) -> Option<bool> {
    let number =
        objc2_app_kit::NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, 0, mtm);
    let window =
        objc2_app_kit::NSApplication::sharedApplication(mtm).windowWithWindowNumber(number)?;
    let Some(content) = window.contentView() else {
        return Some(false);
    };
    let local = content.convertPoint_fromView(window.convertPointFromScreen(point), None);
    Some(page_hit(&content, local).is_some())
}

/// The view a native view holds at `point` (in `parent`'s space), where a
/// cut answers for it: as `parent`'s hitTest: would find with no drag shield
/// over the cuts.
fn page_hit(parent: &NSView, point: NSPoint) -> Option<Retained<NSView>> {
    // Front-most first, as hitTest: visits them.
    let views = parent.subviews().to_vec();
    views
        .iter()
        .rev()
        .filter(|view| view.isKindOfClass(CutView::class()))
        .find_map(|view| view.hitTest(point))
}

/// Where a drag of the app's AppKit carries drops at `point` (in `parent`'s
/// space): the page's view that takes drags there, if a page shows there.
fn page_destination(parent: &NSView, point: NSPoint) -> Option<Retained<NSView>> {
    let mut view = page_hit(parent, point);
    while let Some(current) = view {
        if std::ptr::eq(&*current, parent) {
            return None;
        }
        if current.registeredDraggedTypes().count() > 0 {
            return Some(current);
        }
        // SAFETY: a superview clears its subviews' back pointer as it lets
        // them go, so one still set is alive (main thread).
        view = unsafe { current.superview() };
    }
    None
}

/// Shield the windows' pages while AppKit carries a drag of the app's
/// (`native_drag`), or no longer.
pub(crate) fn shield_drags(on: bool) {
    SHIELDS.with(|shields| {
        for shield in shields.borrow().iter() {
            shield.set_shielding(on);
        }
    });
}

/// A secondary click a native view did not use (a terminal's right click
/// with no program asking for the mouse): zgx gets it as its own, at the
/// same point, so a context menu there opens.
#[allow(dead_code)]
pub(crate) fn forward_secondary_click(view: &NSView, event: &objc2_app_kit::NSEvent) {
    let Some(content) = view.window().and_then(|window| window.contentView()) else {
        return;
    };
    let point = content.convertPoint_fromView(event.locationInWindow(), None);
    let y = if content.isFlipped() {
        point.y
    } else {
        content.frame().size.height - point.y
    };
    let key = Retained::as_ptr(&content) as usize;
    let router = ROUTERS.with(|routers| {
        routers
            .borrow()
            .iter()
            .find(|(view, _)| *view == key)
            .and_then(|(_, router)| router.upgrade())
    });
    let Some(router) = router else {
        return;
    };
    // zgx's points are AppKit's over the window's zoom.
    let zoom = router.zoom.get();
    let (x, y) = (point.x as f32 / zoom, y as f32 / zoom);
    zgx::native_view::post(move || {
        let Some(scene) = router.scene.upgrade() else {
            return;
        };
        use zgx::input::{InputEvent, PointerButton};
        let button = PointerButton::Secondary;
        router
            .input
            .dispatch(&scene, InputEvent::PointerDown { x, y, button });
        router
            .input
            .dispatch(&scene, InputEvent::PointerUp { x, y, button });
    });
}

/// Whether `event`, a key `view` (a native view, a terminal) would keep, is
/// one of the app's shortcuts: a key binding zgx has where focus is, or
/// above it. A key the app's menus take never gets here (AppKit offers them
/// first).
#[cfg(feature = "ghostty")]
pub(crate) fn app_binds_key(view: &NSView, event: &objc2_app_kit::NSEvent) -> bool {
    app_key(view, event, |input, scene, key, modifiers| {
        input.binds_key(scene, key, modifiers)
    })
}

/// Whether `event`, a key `view` (a page, a terminal) would get first, is a
/// shortcut the app keeps whatever has the keyboard
/// (`KeyBinding::reserved`, `Application::reserved_shortcuts`).
pub(crate) fn app_reserves_key(view: &NSView, event: &objc2_app_kit::NSEvent) -> bool {
    app_key(view, event, |input, scene, key, modifiers| {
        input.reserves_key(scene, key, modifiers)
    })
}

/// `ask` of the key `event` is, as zgx names the window's own key presses,
/// with the input and scene of `view`'s window.
fn app_key(
    view: &NSView,
    event: &objc2_app_kit::NSEvent,
    ask: impl FnOnce(
        &zgx::input::InputDispatcher,
        &Scene,
        &zgx::input::Key,
        zgx::input::Modifiers,
    ) -> bool,
) -> bool {
    use objc2_app_kit::NSEventModifierFlags as Flags;
    let Some(router) = view
        .window()
        .and_then(|window| window.contentView())
        .and_then(|content| router_of(&content))
    else {
        return false;
    };
    let Some(scene) = router.scene.upgrade() else {
        return false;
    };
    let flags = event.modifierFlags();
    let modifiers = zgx::input::Modifiers {
        shift: flags.contains(Flags::Shift),
        control: flags.contains(Flags::Control),
        alt: flags.contains(Flags::Option),
        meta: flags.contains(Flags::Command),
    };
    let Some(key) = shortcut_of(event, modifiers) else {
        return false;
    };
    scene
        .try_borrow()
        .is_ok_and(|scene| ask(&router.input, &scene, &key, modifiers))
}

/// The shortcut `event` is, named as zgx names the window's own key presses.
/// The names are the vendored winit's (`zgx_winit_patched`); crates.io's
/// names no AppKit event, so with it no key a page or terminal gets is the
/// app's, as its views never hand one back up anyway.
#[cfg(not(zgx_winit_patched))]
fn shortcut_of(_: &objc2_app_kit::NSEvent, _: zgx::input::Modifiers) -> Option<zgx::input::Key> {
    None
}
#[cfg(zgx_winit_patched)]
fn shortcut_of(
    event: &objc2_app_kit::NSEvent,
    modifiers: zgx::input::Modifiers,
) -> Option<zgx::input::Key> {
    // SAFETY: AppKit's live key event, on the main thread.
    let key = unsafe { winit::platform::macos::key_event_of(std::ptr::from_ref(event).cast()) };
    crate::application::shortcut_of(&key, modifiers)
}

/// A shortcut the app keeps (`app_reserves_key`), the app's first: its
/// menus, and failing them zgx's view, up `view`'s responder chain, which
/// hears it as a shortcut. Whether it was the app's.
pub(crate) fn take_reserved_key(view: &NSView, event: &objc2_app_kit::NSEvent) -> bool {
    // AppKit offers key equivalents to every view; only a focused one's
    // keys are its to give up.
    if event.r#type() != objc2_app_kit::NSEventType::KeyDown || !has_focus(view) {
        return false;
    }
    if !app_reserves_key(view, event) {
        if crate::app_menu::trace_keys() {
            trace_native_key(view, event, "not reserved: the view's first");
        }
        return false;
    }
    let menu = crate::app_menu::offer_key(event);
    if crate::app_menu::trace_keys() {
        trace_native_key(
            view,
            event,
            if menu {
                "reserved: a menu item took it"
            } else {
                "reserved: no menu item took it, to the next responder"
            },
        );
    }
    if !menu {
        // SAFETY: AppKit's own responder chain, on the main thread; the
        // next responder is a live view or the window.
        if let Some(next) = unsafe { view.nextResponder() } {
            next.keyDown(event);
        }
    }
    true
}

/// `ZGX_TRACE_KEYS`: what became of a ⌘ or Control key the focused native
/// `view` was offered, as zgx names it, and whether its window has a
/// router (zgx's key bindings are reachable from it). A page offered the
/// same key twice left it alone: WebKit sent it on.
#[cold]
fn trace_native_key(view: &NSView, event: &objc2_app_kit::NSEvent, what: &str) {
    use objc2_app_kit::NSEventModifierFlags as Flags;
    let flags = event.modifierFlags();
    let modifiers = zgx::input::Modifiers {
        shift: flags.contains(Flags::Shift),
        control: flags.contains(Flags::Control),
        alt: flags.contains(Flags::Option),
        meta: flags.contains(Flags::Command),
    };
    // Shortcuts, not the page's typing.
    if !modifiers.meta && !modifiers.control {
        return;
    }
    let routed = view
        .window()
        .and_then(|window| window.contentView())
        .and_then(|content| router_of(&content))
        .is_some();
    eprintln!(
        "TRACE native-key {:?} as {:?} {modifiers:?} view={} routed={routed}: {what}",
        event.charactersIgnoringModifiers().map(|k| k.to_string()),
        shortcut_of(event, modifiers),
        view.class().name().to_string_lossy(),
    );
}

/// The router of `content`'s window, if it has native views.
fn router_of(content: &NSView) -> Option<Rc<Router>> {
    let key = content as *const NSView as usize;
    ROUTERS.with(|routers| {
        routers
            .borrow()
            .iter()
            .find(|(view, _)| *view == key)
            .and_then(|(_, router)| router.upgrade())
    })
}

/// Follow the pointer where zgx's view does not hear it (once per process):
/// AppKit sends mouse moves to the key window's first responder, so while a
/// page or a terminal has keyboard focus zgx's view hears none. A local
/// monitor sees each move before it is sent and takes nothing from it.
fn watch_pointer() {
    thread_local! {
        static WATCHING: Cell<bool> = const { Cell::new(false) };
    }
    if WATCHING.replace(true) {
        return;
    }
    let block = block2::RcBlock::new(
        |event: std::ptr::NonNull<objc2_app_kit::NSEvent>| -> *mut objc2_app_kit::NSEvent {
            // SAFETY: AppKit passes a valid event for the handler's duration.
            pointer_moved(unsafe { event.as_ref() }, true);
            event.as_ptr()
        },
    );
    // The monitor lives as long as the app.
    // SAFETY: the handler returns the event it was given (valid, or AppKit
    // would not have passed it); its only caller, `Surfaces::new`, checked
    // it runs on the main thread, where AppKit calls the handler.
    let monitor = unsafe {
        objc2_app_kit::NSEvent::addLocalMonitorForEventsMatchingMask_handler(
            objc2_app_kit::NSEventMask::MouseMoved,
            &block,
        )
    };
    std::mem::forget(monitor);
}

thread_local! {
    /// Whether `watch_modifiers` installed its monitor.
    static WATCHING_MODIFIERS: Cell<bool> = const { Cell::new(false) };
}

/// Whether `Ui::modifiers` follows the monitor (`watch_modifiers`), not
/// winit: once native views are in the process, winit's report can be a
/// key's that a page passed back, after the change it described.
pub(crate) fn modifiers_watched() -> bool {
    WATCHING_MODIFIERS.with(Cell::get)
}

/// Follow the modifier keys whatever holds the keyboard (once per process,
/// as native views first show): AppKit sends `flagsChanged:` to the key
/// window's first responder, so while a page or a terminal has keyboard
/// focus winit hears no modifier change. And a key a page hands back
/// (one it didn't take) reaches winit with the modifiers it was pressed
/// with, which winit reports as a change after the fact: Command left held.
/// A local monitor sees each `flagsChanged:` before it is sent, whoever it
/// goes to, and takes nothing from it; from then on it alone writes
/// `Ui::modifiers`.
fn watch_modifiers() {
    if WATCHING_MODIFIERS.replace(true) {
        return;
    }
    let block = block2::RcBlock::new(
        |event: std::ptr::NonNull<objc2_app_kit::NSEvent>| -> *mut objc2_app_kit::NSEvent {
            // SAFETY: AppKit passes a valid event for the handler's duration.
            modifiers_changed(unsafe { event.as_ref() });
            event.as_ptr()
        },
    );
    // The monitor lives as long as the app.
    // SAFETY: the handler returns the event it was given (valid, or AppKit
    // would not have passed it); its only caller, `Surfaces::new`, checked
    // it runs on the main thread, where AppKit calls the handler.
    let monitor = unsafe {
        objc2_app_kit::NSEvent::addLocalMonitorForEventsMatchingMask_handler(
            objc2_app_kit::NSEventMask::FlagsChanged,
            &block,
        )
    };
    std::mem::forget(monitor);
}

/// The modifier keys changed in a window with native views, whatever holds
/// its keyboard: `Ui::modifiers` follows (`zgx::input::set_held_modifiers`).
fn modifiers_changed(event: &objc2_app_kit::NSEvent) {
    use objc2_app_kit::NSEventModifierFlags as Flags;
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(window) = event.window(mtm).filter(|window| window.isKeyWindow()) else {
        return;
    };
    let Some(content) = window.contentView() else {
        return;
    };
    let Some(router) = router_of(&content) else {
        return;
    };
    let flags = event.modifierFlags();
    let held = zgx::input::Modifiers {
        shift: flags.contains(Flags::Shift),
        control: flags.contains(Flags::Control),
        alt: flags.contains(Flags::Option),
        meta: flags.contains(Flags::Command),
    };
    zgx::native_view::post(move || {
        if let Some(runtime) = router.runtime.upgrade() {
            zgx::input::set_held_modifiers(&runtime, held);
        }
    });
}

/// A mouse move in a window with native views that zgx's view will not
/// hear: route it as the host routes the moves it does hear. `monitored`:
/// AppKit's (not a diagnostic's), heard only by the key window.
fn pointer_moved(event: &objc2_app_kit::NSEvent, monitored: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // An inactive window hovers nothing (its host sent zgx a leave).
    let Some(window) = event
        .window(mtm)
        .filter(|window| !monitored || window.isKeyWindow())
    else {
        return;
    };
    let Some(content) = window.contentView() else {
        return;
    };
    let heard = window.firstResponder().is_some_and(|responder| {
        std::ptr::eq(
            Retained::as_ptr(&responder) as *const c_void,
            Retained::as_ptr(&content) as *const c_void,
        )
    });
    if heard {
        return;
    }
    let Some(router) = router_of(&content) else {
        return;
    };
    let point = content.convertPoint_fromView(event.locationInWindow(), None);
    let size = content.frame().size;
    let y = if content.isFlipped() {
        point.y
    } else {
        size.height - point.y
    };
    let (x, y) = (point.x as f32, y as f32);
    if x < 0. || y < 0. || x > size.width as f32 || y > size.height as f32 {
        return;
    }
    let zoom = router.zoom.get();
    let (x, y) = (x / zoom, y / zoom);
    let (step, report) = router.track(x, y, false);
    if step == PointerStep::Move {
        router.unheard.set(Some((x, y)));
    }
    if matches!(step, PointerStep::Over(_)) && report.is_empty() {
        return;
    }
    zgx::native_view::post(move || {
        report.apply();
        let Some(scene) = router.scene.upgrade() else {
            return;
        };
        use zgx::input::InputEvent;
        match step {
            PointerStep::Move => {
                router
                    .input
                    .dispatch(&scene, InputEvent::PointerMove { x, y });
            }
            PointerStep::Leave(_) => {
                router.input.dispatch(&scene, InputEvent::PointerLeave);
            }
            PointerStep::Over(_) => {}
        }
    });
}

/// The cursor zgx shows at `event`'s point in `view`'s window (what it
/// draws over a native view there: a pane's grip), if it sets one.
#[allow(dead_code)]
pub(crate) fn zgx_cursor_at(
    view: &NSView,
    event: &objc2_app_kit::NSEvent,
) -> Option<zgx::cursor::Cursor> {
    let content = view.window().and_then(|window| window.contentView())?;
    let point = content.convertPoint_fromView(event.locationInWindow(), None);
    let y = if content.isFlipped() {
        point.y
    } else {
        content.frame().size.height - point.y
    };
    let key = Retained::as_ptr(&content) as usize;
    let router = ROUTERS.with(|routers| {
        routers
            .borrow()
            .iter()
            .find(|(view, _)| *view == key)
            .and_then(|(_, router)| router.upgrade())
    })?;
    let scene = router.scene.upgrade()?;
    let scene = scene.try_borrow().ok()?;
    let zoom = router.zoom.get();
    scene.cursor_at(point.x as f32 / zoom, y as f32 / zoom)
}

/// Whether `view` or a view in it has its window's keyboard focus.
pub(super) fn has_focus(view: &NSView) -> bool {
    view.window()
        .and_then(|window| window.firstResponder())
        .and_then(|responder| responder.downcast::<NSView>().ok())
        .is_some_and(|responder| responder.isDescendantOf(view))
}

/// One Core Animation transaction, without implicit animation: committed on drop.
pub(crate) struct Transaction;
impl Transaction {
    pub fn begin() -> Self {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        Self
    }
}
impl Drop for Transaction {
    fn drop(&mut self) {
        CATransaction::commit();
    }
}

/// Send what is committed to the window server now, rather than as the run
/// loop next sleeps.
pub(crate) fn commit_now() {
    CATransaction::flush();
}

/// What cut views ask where input goes (`hitTest:` runs inside AppKit's
/// event dispatch, possibly re-entrantly while zgx holds its state).
pub(crate) struct Router {
    pub scene: Weak<RefCell<Scene>>,
    pub input: InputDispatcher,
    pub natives: NativeViews,
    /// The pointer over native views (zgx's leave, pages' pointers).
    pub pointer: zgx::native_view::NativePointer,
    /// The last move the pointer monitor routed to zgx itself, for the
    /// host's cursor (see `NativeHost::take_unheard_pointer`).
    pub unheard: Cell<Option<(f32, f32)>>,
    /// The window's zoom (`Ui::zoom`): AppKit's points are zgx's times it.
    pub zoom: Cell<f32>,
    /// Where the modifier keys a native view's focus hides from winit go
    /// (`Ui::modifiers`).
    pub runtime: zgx::reactive::WeakRuntime,
}
impl Router {
    /// The pointer moved to window point `(x, y)`: what zgx hears.
    pub fn track(&self, x: f32, y: f32, held: bool) -> (PointerStep, PageReport) {
        let route = self.route(x, y);
        self.pointer.moved(&self.natives, route, held, x, y)
    }
    /// The native view shown at window point `(x, y)`, which a drag there
    /// drops on (`PlaneSplit::native_at`); none mid-frame.
    pub fn shown(&self, x: f32, y: f32) -> Option<NodeId> {
        let scene = self.scene.upgrade()?;
        let scene = scene.try_borrow().ok()?;
        self.natives.split().native_at(&scene, x, y)
    }
    fn route(&self, x: f32, y: f32) -> PointerRoute {
        let split = self.natives.split();
        let Some(scene) = self.scene.upgrade() else {
            return PointerRoute::Ui;
        };
        match scene.try_borrow() {
            Ok(scene) => split.route(&scene, &self.input, x, y),
            // Mid-frame: the front-most page whose visible box holds the point.
            Err(_) => split
                .natives()
                .iter()
                .rev()
                .find(|placement| {
                    placement.seen()
                        && placement.visible().is_some_and(|r| {
                            x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height
                        })
                })
                .map_or(PointerRoute::Ui, |placement| {
                    PointerRoute::Native(placement.node)
                }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// The outermost cut of a native view: routes hit testing for it.
    Route,
    /// Inside a routing cut: hit tests as any view.
    Inner,
    /// Around a backdrop: never hit.
    Passive,
}
pub(crate) struct CutState {
    node: Cell<Option<NodeId>>,
    role: Role,
    router: Option<Rc<Router>>,
}
// SAFETY (this and the two classes below): NSView subclasses, main-thread
// only as NSView is, with no Drop needing more than the ivars' own; each
// method's signature is AppKit's (`-(BOOL)isFlipped`,
// `-(NSView *)hitTest:(NSPoint)`, returned unretained, and
// `-(CALayer *)makeBackingLayer`, returned as `method_id` retains it).
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZgxNativeCutView"]
    #[ivars = CutState]
    pub(crate) struct CutView;
    impl CutView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let state = self.ivars();
            let through = match state.role {
                Role::Passive => false,
                Role::Inner => true,
                Role::Route => match (state.node.get(), &state.router) {
                    (Some(node), Some(router)) => {
                        let zoom = router.zoom.get();
                        let (x, y) = (point.x as f32 / zoom, point.y as f32 / zoom);
                        // While AppKit carries a drag of the app's, it goes
                        // to what shows there (a scrim taking presses does
                        // not hide the page), as the host handed it off.
                        if crate::native_drag::handed_off() {
                            router.shown(x, y) == Some(node)
                        } else {
                            router.route(x, y) == PointerRoute::Native(node)
                        }
                    }
                    _ => false,
                },
            };
            if !through {
                return std::ptr::null_mut();
            }
            // SAFETY: NSView's `hitTest:`, returning an unretained view (or
            // nil) the window's hierarchy keeps alive, handed on as such.
            let hit: *mut NSView = unsafe { msg_send![super(self), hitTest: point] };
            // The cut itself is no target: only what it holds.
            if std::ptr::eq(hit, self as *const Self as *const NSView) {
                std::ptr::null_mut()
            } else {
                hit
            }
        }
    }
);

pub(crate) struct BackdropState {
    radius: Cell<f64>,
}
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZgxBackdropView"]
    #[ivars = BackdropState]
    pub(crate) struct BackdropView;
    impl BackdropView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
        #[unsafe(method_id(makeBackingLayer))]
        fn make_backing_layer(&self) -> Retained<CALayer> {
            // Samples the composited layer tree live (pages included).
            // SAFETY: CABackdropLayer is a private CALayer subclass (`class!`
            // panics if it is gone); `+layer` returns it autoreleased, which
            // `Retained` retains. Its (unpublished) setters take BOOL and
            // CGFloat (f64); a release without one raises an Objective-C
            // exception, which aborts rather than continuing.
            unsafe {
                let layer: Retained<CALayer> = msg_send![objc2::class!(CABackdropLayer), layer];
                let _: () = msg_send![&*layer, setAllowsGroupBlending: true];
                let _: () = msg_send![&*layer, setAllowsGroupOpacity: true];
                let _: () = msg_send![&*layer, setIgnoresOffscreenGroups: true];
                let _: () = msg_send![&*layer, setAllowsInPlaceFiltering: false];
                // Blurred at a quarter of the pixels: a blur keeps no detail.
                let _: () = msg_send![&*layer, setScale: 0.25f64];
                layer
            }
        }
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZgxOverlayPlaneView"]
    pub(crate) struct OverlayView;
    impl OverlayView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

/// `NSDragOperation` as `NSUInteger` (NSDraggingDestination's informal
/// methods): none.
const DRAG_NONE: NSUInteger = 0;

#[derive(Default)]
pub(crate) struct ShieldState {
    /// The page's view the drag is over, and what it last answered.
    over: RefCell<Option<Retained<NSView>>>,
    answer: Cell<NSUInteger>,
}
// SAFETY: an NSView subclass, main-thread only as NSView is; its methods
// have AppKit's signatures (`-(BOOL)isFlipped`, `-(NSView *)hitTest:`,
// NSDraggingDestination's informal ones: `NSDragOperation` as `NSUInteger`,
// `BOOL` as `bool`, the dragging info as an object).
define_class!(
    /// Over everything in a window while AppKit carries a drag of the app's
    /// (`native_drag`), the destination AppKit finds there: AppKit picks
    /// a drag's destination by the views registered for it under the
    /// pointer, not by the cuts' hit testing, so a page under zgx's paint
    /// (an open popover) would take the drop. The shield hands the drag to
    /// the page only where it shows (`Router::shown`), and elsewhere drops
    /// nothing. Registered for drags only meanwhile: other apps' drags reach
    /// pages and winit as before.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZgxDragShieldView"]
    #[ivars = ShieldState]
    pub(crate) struct DragShield;
    impl DragShield {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let frame = self.frame();
            let inside = point.x >= frame.origin.x
                && point.y >= frame.origin.y
                && point.x < frame.origin.x + frame.size.width
                && point.y < frame.origin.y + frame.size.height;
            if crate::native_drag::handed_off() && inside {
                self as *const Self as *mut NSView
            } else {
                std::ptr::null_mut()
            }
        }
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &AnyObject) -> NSUInteger {
            self.track(sender)
        }
        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, sender: &AnyObject) -> NSUInteger {
            self.track(sender)
        }
        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, sender: Option<&AnyObject>) {
            if let Some(page) = self.ivars().over.take() {
                exited(&page, sender);
            }
        }
        #[unsafe(method(prepareForDragOperation:))]
        fn prepare_for_drag_operation(&self, sender: &AnyObject) -> bool {
            self.prepare(sender)
        }
        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &AnyObject) -> bool {
            self.perform(sender)
        }
        #[unsafe(method(concludeDragOperation:))]
        fn conclude_drag_operation(&self, sender: Option<&AnyObject>) {
            if let Some(page) = self.ivars().over.take()
                && page.respondsToSelector(sel!(concludeDragOperation:))
            {
                // SAFETY: NSDraggingDestination's, which the view answers.
                let _: () = unsafe { msg_send![&*page, concludeDragOperation: sender] };
            }
        }
    }
);
impl DragShield {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(ShieldState::default());
        // SAFETY: NSView's designated `- (instancetype)initWithFrame:(NSRect)`
        // on a fresh allocation of this class, its ivars set.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        view
    }
    fn page(&self) -> Option<Retained<NSView>> {
        self.ivars().over.borrow().clone()
    }
    /// Whether the drop goes ahead: only on a page, if it agrees.
    fn prepare(&self, sender: &AnyObject) -> bool {
        let Some(page) = self.page() else {
            return false;
        };
        if !page.respondsToSelector(sel!(prepareForDragOperation:)) {
            return true;
        }
        // SAFETY: NSDraggingDestination's, which the view answers.
        unsafe { msg_send![&*page, prepareForDragOperation: sender] }
    }
    /// Drop on the page, if over one: whether it took it.
    fn perform(&self, sender: &AnyObject) -> bool {
        let Some(page) = self.page() else {
            return false;
        };
        if !page.respondsToSelector(sel!(performDragOperation:)) {
            return false;
        }
        // SAFETY: NSDraggingDestination's, which the view answers.
        unsafe { msg_send![&*page, performDragOperation: sender] }
    }
    fn set_shielding(&self, on: bool) {
        if hide_idle_overlay_views() {
            self.setHidden(!on);
        }
        if on {
            // What a drag of the app's carries (`native_drag::writer`).
            // SAFETY: AppKit's constant type names, immutable statics.
            let types = unsafe {
                [
                    NSPasteboardTypeFileURL,
                    NSPasteboardTypeURL,
                    NSPasteboardTypeString,
                    NSPasteboardTypeTIFF,
                    NSPasteboardTypePNG,
                ]
            };
            self.registerForDraggedTypes(&NSArray::from_slice(&types));
        } else {
            self.unregisterDraggedTypes();
            self.ivars().over.take();
        }
    }
    /// The drag moved (or came in): the page shown under it hears it, as
    /// it would from AppKit, and one it left hears it go.
    fn track(&self, sender: &AnyObject) -> NSUInteger {
        // SAFETY: NSDraggingInfo's `- (NSPoint)draggingLocation`, in the
        // window's base space.
        let location: NSPoint = unsafe { msg_send![sender, draggingLocation] };
        // SAFETY: a superview clears its subviews' back pointer as it lets
        // them go, so one still set is alive (main thread).
        let page = unsafe { self.superview() }.and_then(|parent| {
            let point = parent.convertPoint_fromView(location, None);
            page_destination(&parent, point)
        });
        let left = self.ivars().over.replace(page.clone());
        let same = match (&left, &page) {
            (Some(left), Some(page)) => Retained::as_ptr(left) == Retained::as_ptr(page),
            _ => false,
        };
        if !same && let Some(left) = left {
            exited(&left, Some(sender));
        }
        let Some(page) = page else {
            self.ivars().answer.set(DRAG_NONE);
            return DRAG_NONE;
        };
        // SAFETY (both): NSDraggingDestination's, which the view answers.
        let answer = if !same {
            match page.respondsToSelector(sel!(draggingEntered:)) {
                true => unsafe { msg_send![&*page, draggingEntered: sender] },
                false => DRAG_NONE,
            }
        } else if page.respondsToSelector(sel!(draggingUpdated:)) {
            unsafe { msg_send![&*page, draggingUpdated: sender] }
        } else {
            // One that does not follow its drag keeps its first answer.
            self.ivars().answer.get()
        };
        self.ivars().answer.set(answer);
        answer
    }
}

/// Tell `page` the drag left it (NSDraggingDestination's, if it answers).
fn exited(page: &NSView, sender: Option<&AnyObject>) {
    if page.respondsToSelector(sel!(draggingExited:)) {
        // SAFETY: NSDraggingDestination's, which the view answers.
        let _: () = unsafe { msg_send![page, draggingExited: sender] };
    }
}

fn cg(rect: Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(rect.x as CGFloat, rect.y as CGFloat),
        CGSize::new(
            rect.width.max(0.) as CGFloat,
            rect.height.max(0.) as CGFloat,
        ),
    )
}
/// Places `content` at `placement`: at its laid-out size, drawn scaled about its
/// centre when an ancestor scales it, so the page inside keeps its size (a
/// scale-in doesn't re-lay out a web page every frame).
fn draw_scaled(content: &NSView, cut: &NSView, placement: &NativePlacement) {
    let frame = placement.frame;
    let (w, h) = placement.size;
    let (sx, sy) = if w > 0. && h > 0. { (frame.width / w, frame.height / h) } else { (1., 1.) };
    let scaled = (sx - 1.).abs() > 1e-3 || (sy - 1.).abs() > 1e-3;
    let rect = if scaled {
        let (cx, cy) = (frame.x + frame.width / 2., frame.y + frame.height / 2.);
        Rect { x: cx - w / 2., y: cy - h / 2., width: w, height: h }
    } else {
        frame
    };
    // Origin and size together, in the cut's (flipped) space, on whole device
    // pixels: layout puts a box between them (a sidebar dragged to 263.4
    // points), and a view there has its layers resampled by the compositor, a
    // web page's text soft all over. `cut`, the view holding it, fills the
    // window, so its space's pixels are the window's.
    let rect = if scaled {
        ns(rect)
    } else {
        cut.backingAlignedRect_options(ns(rect), NSAlignmentOptions::AlignAllEdgesNearest)
    };
    content.setFrame(rect);
    let Some(layer) = content.layer() else { return };
    let transform = if scaled {
        // The layer scales about its anchor point; the shift keeps its centre still.
        let a = layer.anchorPoint();
        let (sx, sy, w, h) = (sx as CGFloat, sy as CGFloat, w as CGFloat, h as CGFloat);
        CGAffineTransform { a: sx, b: 0., c: 0., d: sy, tx: (1. - sx) * (0.5 - a.x) * w, ty: (1. - sy) * (0.5 - a.y) * h }
    } else {
        CGAffineTransform { a: 1., b: 0., c: 0., d: 1., tx: 0., ty: 0. }
    };
    layer.setAffineTransform(transform);
}
fn ns(rect: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.x as f64, rect.y as f64),
        NSSize::new(rect.width.max(0.) as f64, rect.height.max(0.) as f64),
    )
}
fn rect_of(rect: CGRect) -> Rect {
    Rect::new(
        rect.origin.x as f32,
        rect.origin.y as f32,
        rect.size.width as f32,
        rect.size.height as f32,
    )
}
/// Whether `layer`'s own space (its sublayers', its mask's) runs top-down.
fn top_down(layer: &CALayer) -> bool {
    let mut flips = 0;
    let mut current = Some(layer.retain());
    while let Some(layer) = current {
        flips += usize::from(layer.isGeometryFlipped());
        current = layer.superlayer();
    }
    flips % 2 == 1
}
/// A top-down rectangle in a layer's space of `height` with that orientation.
fn in_space(rect: Rect, height: f32, top_down: bool) -> CGRect {
    if top_down {
        cg(rect)
    } else {
        cg(Rect::new(
            rect.x,
            height - rect.y - rect.height,
            rect.width,
            rect.height,
        ))
    }
}
/// `rect` in AppKit's points, in zgx's: over the window's zoom.
fn unzoomed(rect: Rect, zoom: f32) -> Rect {
    Rect::new(
        rect.x / zoom,
        rect.y / zoom,
        rect.width / zoom,
        rect.height / zoom,
    )
}
/// A layer frame in its owner's space, back to top-down coordinates.
fn from_space(frame: CGRect, height: f32, top_down: bool) -> Rect {
    let rect = rect_of(frame);
    if top_down {
        rect
    } else {
        Rect::new(
            rect.x,
            height - rect.y - rect.height,
            rect.width,
            rect.height,
        )
    }
}
/// A box of `size` with corner radii (top-left, top-right, bottom-right,
/// bottom-left), at the origin of a space with that orientation.
fn rounded_path(size: (f32, f32), radii: [f32; 4], top_down: bool) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    let (width, height) = (size.0 as CGFloat, size.1 as CGFloat);
    // In a bottom-up space the top corners are at y = height.
    let [tl, tr, br, bl] = radii.map(|radius| radius.max(0.) as CGFloat);
    let (top, bottom) = if top_down { (0., height) } else { (height, 0.) };
    let null = std::ptr::null();
    // SAFETY: a null transform is CGPath's documented "none".
    unsafe {
        CGMutablePath::move_to_point(Some(&path), null, tl, top);
        CGMutablePath::add_arc_to_point(Some(&path), null, width, top, width, bottom, tr);
        CGMutablePath::add_arc_to_point(Some(&path), null, width, bottom, 0., bottom, br);
        CGMutablePath::add_arc_to_point(Some(&path), null, 0., bottom, 0., top, bl);
        CGMutablePath::add_arc_to_point(Some(&path), null, 0., top, width, top, tl);
    }
    CGMutablePath::close_subpath(Some(&path));
    path
}
fn black() -> CFRetained<CGColor> {
    CGColor::new_srgb(0., 0., 0., 1.)
}
/// Changes to `layer` never animate implicitly.
/// A backdrop ramp's gradient stops: alpha rising from 0 at each end to 1
/// `fraction` of the height in, quadratically (as blur.wgsl ramps sigma), and
/// full between. `fraction` past a half meets in the middle.
fn ramp_stops(
    fraction: f32,
) -> (
    Vec<CFRetained<CGColor>>,
    Vec<Retained<objc2_foundation::NSNumber>>,
) {
    const STEPS: usize = 12;
    let fraction = fraction.clamp(0., 0.5) as f64;
    let mut colors = Vec::with_capacity(2 * (STEPS + 1));
    let mut locations = Vec::with_capacity(2 * (STEPS + 1));
    for at in 0..=STEPS {
        let t = at as f64 / STEPS as f64;
        colors.push(CGColor::new_srgb(0., 0., 0., t * t));
        locations.push(objc2_foundation::NSNumber::new_f64(fraction * t));
    }
    for at in (0..=STEPS).rev() {
        let t = at as f64 / STEPS as f64;
        colors.push(CGColor::new_srgb(0., 0., 0., t * t));
        locations.push(objc2_foundation::NSNumber::new_f64(1. - fraction * t));
    }
    (colors, locations)
}
fn no_actions(layer: &CALayer) {
    // SAFETY: `setActions:` takes an NSDictionary of NSString keys to
    // CAAction objects; NSNull is the documented "no action" value.
    unsafe {
        let null = objc2_foundation::NSNull::null();
        let keys = [
            "bounds",
            "position",
            "frame",
            "path",
            "cornerRadius",
            "hidden",
            "opacity",
            "backgroundColor",
            "mask",
            "filters",
            "contents",
            "sublayers",
            "colors",
            "locations",
        ];
        let keys: Vec<Retained<NSString>> =
            keys.iter().map(|key| NSString::from_str(key)).collect();
        let values: Vec<&AnyObject> = keys.iter().map(|_| &**null as &AnyObject).collect();
        let keys: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
        let actions =
            objc2_foundation::NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
        let _: () = msg_send![layer, setActions: &*actions];
    }
}

/// A cut view and its mask.
struct Cut {
    view: Retained<CutView>,
    mask: Option<Retained<CALayer>>,
    /// What it masks to, the orientation and height it was placed for.
    shape: Option<(Option<Shape>, bool, f32)>,
}
impl Cut {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        node: Option<NodeId>,
        role: Role,
        router: Option<Rc<Router>>,
    ) -> Self {
        // SAFETY: NSView's designated initializer, on a fresh allocation
        // with its ivars set.
        let view: Retained<CutView> = unsafe {
            let object = mtm.alloc::<CutView>().set_ivars(CutState {
                node: Cell::new(node),
                role,
                router,
            });
            msg_send![super(object), initWithFrame: frame]
        };
        view.setWantsLayer(true);
        view.setAutoresizesSubviews(false);
        if role != Role::Inner {
            view.setHidden(true);
        }
        if let Some(layer) = view.layer() {
            no_actions(&layer);
        }
        Self {
            view,
            mask: None,
            shape: None,
        }
    }
    /// Mask what it holds to `shape` (none: nothing cut).
    fn cut(&mut self, shape: Option<Shape>) {
        let Some(layer) = self.view.layer() else {
            return;
        };
        let down = top_down(&layer);
        let height = layer.bounds().size.height as f32;
        let key = (shape, down, height);
        if self.shape == Some(key) {
            return;
        }
        self.shape = Some(key);
        CUT_MUTATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(shape) = shape else {
            // SAFETY: removing a mask has no precondition.
            unsafe { layer.setMask(None) };
            self.mask = None;
            return;
        };
        let (frame, radii) = match shape {
            Shape::Rect(rect) => (rect, [0.; 4]),
            Shape::Round(round) => (round.rect, round.radii),
        };
        let uniform = if clip_mode() == ClipMode::Legacy {
            radii
                .iter()
                .all(|r| (r - radii[0]).abs() < 0.01)
                .then_some((radii[0], CA_ALL_CORNERS))
        } else {
            uniform_corner_mask(radii, down)
        };
        let wants_shape = uniform.is_none();
        let reusable = self
            .mask
            .as_ref()
            .is_some_and(|mask| mask.isKindOfClass(CAShapeLayer::class()) == wants_shape);
        if !reusable {
            let mask: Retained<CALayer> = if wants_shape {
                Retained::into_super(CAShapeLayer::new())
            } else {
                let mask = CALayer::new();
                mask.setBackgroundColor(Some(&black()));
                mask
            };
            no_actions(&mask);
            // SAFETY: a mask must have no superlayer: this one was just
            // made, and masks only this layer.
            unsafe { layer.setMask(Some(&mask)) };
            self.mask = Some(mask);
        }
        let mask = self.mask.as_ref().expect("made above");
        mask.setFrame(in_space(frame, height, down));
        if let Some((radius, corner_mask)) = uniform {
            mask.setCornerRadius(radius as CGFloat);
            // SAFETY: standard macOS 10.13+ `CALayer` property taking `CACornerMask` (NSUInteger).
            unsafe {
                let _: () = msg_send![&**mask, setMaskedCorners: corner_mask];
            }
        } else {
            let shape = mask
                .downcast_ref::<CAShapeLayer>()
                .expect("made as a shape");
            shape.setPath(Some(&rounded_path(
                (frame.width, frame.height),
                radii,
                down,
            )));
        }
    }
}
struct Clip {
    cuts: Vec<Cut>,
    /// The native view it holds, and the controller when a page or a terminal.
    content: Option<Retained<NSView>>,
    web: Option<zgx::web_view::WebView>,
    term: Option<zgx::terminal::Terminal>,
    placed: Option<NativePlacement>,
    background: Option<Retained<objc2_app_kit::NSColor>>,
    /// How much its node showed zoomed when it last painted
    /// (`PlaneSplit::native_zoom`), which its content keeps while hidden.
    zoom: f64,
    /// Native corner clip last applied directly to `content.layer` (`(radius, maskedCorners, masksToBounds)`).
    content_clip: Option<(u32, usize, bool)>,
    /// Native corner clip last applied to `cuts[1]` when clipping two distinct non-zero radii
    /// without a `CALayer.mask` (`(radius, maskedCorners)`).
    inner_bounds_clip: Option<(u32, usize)>,
}
/// Whether another clip than the one ending in `inner` (another window's: a
/// window has one a page) holds `view`.
fn held_elsewhere(view: &NSView, inner: &NSView) -> bool {
    // SAFETY: a superview clears its subviews' back pointer as it lets them
    // go, so one still set is alive (main thread).
    unsafe { view.superview() }.is_some_and(|held| {
        !std::ptr::eq(&*held, inner) && held.downcast_ref::<CutView>().is_some()
    })
}
impl Clip {
    /// Its content, unless another window has taken it since.
    fn held(&self) -> Option<&Retained<NSView>> {
        self.content
            .as_ref()
            .filter(|content| !held_elsewhere(content, self.inner()))
    }
    fn outer(&self) -> &CutView {
        &self.cuts[0].view
    }
    fn inner(&self) -> &CutView {
        &self.cuts[self.cuts.len() - 1].view
    }
}
struct Backdrop {
    cuts: Vec<Cut>,
    view: Retained<BackdropView>,
    own: Option<Retained<CALayer>>,
    /// The vertical ramp masking the blur in from its top and bottom edges
    /// (`BackdropPlacement::fade`), kept while it has one.
    ramp: Option<Retained<CAGradientLayer>>,
    /// The horizontal ramp masking the vertical one, so the blur fades in from
    /// all four edges as the GPU's does.
    ramp_x: Option<Retained<CAGradientLayer>>,
    placed: Option<BackdropPlacement>,
}

pub(crate) struct Surfaces {
    last_scale: Option<CGFloat>,
    mtm: MainThreadMarker,
    parent: Retained<NSView>,
    router: Rc<Router>,
    clips: Vec<(NodeId, Clip)>,
    backdrops: Vec<Backdrop>,
    overlay_view: Retained<OverlayView>,
    /// Over the overlay: where AppKit carries a drag of the app's
    /// (`DragShield`).
    shield: Retained<DragShield>,
    overlay_root: Retained<CALayer>,
    overlay_host: Retained<CALayer>,
    /// The overlay's box as last shown (None: hidden), with the orientation
    /// and height of the space it was placed in.
    overlay_shown: Option<(Option<Rect>, bool, f32)>,
    /// The page that held keyboard focus at the last check.
    focus: Option<NodeId>,
    /// zgx's keyboard focus at the last check: a change since is zgx's own
    /// (Tab, a script's `focus()`), which a host's platform view follows.
    zgx_focus: Option<NodeId>,
    shared: Rc<RefCell<Shared>>,
    /// The window's zoom, which terminals and pages follow.
    zoom: f64,
}
/// A native view's cuts and what they hold, as diagnostics read them.
type ClipViews = (NodeId, Vec<Retained<CutView>>, Option<Retained<NSView>>);
/// What diagnostics read (live AppKit views).
#[derive(Default)]
struct Shared {
    parent: Option<Retained<NSView>>,
    clips: Vec<ClipViews>,
    backdrops: Vec<(Vec<Retained<CutView>>, Retained<BackdropView>)>,
    overlay_view: Option<Retained<OverlayView>>,
    overlay_host: Option<Retained<CALayer>>,
    /// The window's zoom: reports give zgx's points, AppKit's over it.
    zoom: f32,
}

fn ns_window(window: &winit::window::Window) -> Option<Retained<objc2_app_kit::NSWindow>> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: winit's content view, alive while its window is (borrowed
    // here); winit hands out an AppKit handle only on the main thread.
    let view = unsafe { Retained::<NSView>::retain(handle.ns_view.as_ptr().cast()) }?;
    view.window()
}

/// Turns the window's cursor rects off for good. winit shows zgx's cursor
/// through a rect over its whole view, and WebKit sets no cursor of its own
/// (the I-beam over text, the hand over links) while another view's rect is in
/// force; turning them off only while the pointer was over a page lagged it
/// by a frame, and a page that missed its moment kept the wrong cursor. zgx
/// sets its cursors directly instead (`set_cursor`), as WebKit does.
pub fn disable_cursor_rects(window: &winit::window::Window) {
    if let Some(ns_window) = ns_window(window) {
        ns_window.disableCursorRects();
    }
}

/// Hides the pointer or shows it again, for a locked pointer (`Host::
/// sync_pointer_lock`). AppKit counts hides: each hide is matched by one
/// show. winit's own hiding is an invisible cursor in a cursor rect, which
/// does nothing with the window's rects off (`disable_cursor_rects`).
pub fn show_cursor(shown: bool) {
    if shown {
        objc2_app_kit::NSCursor::unhide();
    } else {
        objc2_app_kit::NSCursor::hide();
    }
}

/// Shows `cursor`, if the pointer is over this window (an app sets the cursor
/// only for its own windows).
pub fn set_cursor(window: &winit::window::Window, cursor: winit::window::CursorIcon) {
    use objc2_app_kit::NSCursor;
    use winit::window::CursorIcon as C;
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    let mtm = MainThreadMarker::from(&*ns_window);
    let under = objc2_app_kit::NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
        objc2_app_kit::NSEvent::mouseLocation(),
        0,
        mtm,
    );
    // Over the window, or over one of its popups (`popup_window`).
    let ours = under == ns_window.windowNumber()
        || ns_window
            .childWindows()
            .is_some_and(|children| children.iter().any(|child| child.windowNumber() == under));
    if !ours {
        return;
    }
    // AppKit's unpublished cursors, as winit (and Safari) use them: the
    // help, zoom, diagonal-resize and busy cursors. The arrow if one is gone.
    fn private(selector: objc2::runtime::Sel) -> Retained<NSCursor> {
        let class = NSCursor::class();
        // SAFETY: NSObject's `+respondsToSelector:`, returning BOOL.
        let responds: bool = unsafe { msg_send![class, respondsToSelector: selector] };
        let cursor: Option<Retained<NSCursor>> = if responds {
            // SAFETY: each selector named below is a class method taking
            // nothing and returning an autoreleased NSCursor (as winit uses
            // them), which `Retained` retains.
            unsafe { msg_send![class, performSelector: selector] }
        } else {
            None
        };
        cursor.unwrap_or_else(NSCursor::arrowCursor)
    }
    // The resize cursors' replacements need macOS 15; these work on every version.
    #[allow(deprecated)]
    let ns_cursor = match cursor {
        C::Help => private(objc2::sel!(_helpCursor)),
        C::ZoomIn => private(objc2::sel!(_zoomInCursor)),
        C::ZoomOut => private(objc2::sel!(_zoomOutCursor)),
        C::NeResize => private(objc2::sel!(_windowResizeNorthEastCursor)),
        C::NwResize => private(objc2::sel!(_windowResizeNorthWestCursor)),
        C::SeResize => private(objc2::sel!(_windowResizeSouthEastCursor)),
        C::SwResize => private(objc2::sel!(_windowResizeSouthWestCursor)),
        C::NeswResize => private(objc2::sel!(_windowResizeNorthEastSouthWestCursor)),
        C::NwseResize => private(objc2::sel!(_windowResizeNorthWestSouthEastCursor)),
        // What Safari and Chrome show for both.
        C::Wait | C::Progress => private(objc2::sel!(busyButClickableCursor)),
        C::Pointer => NSCursor::pointingHandCursor(),
        C::Text => NSCursor::IBeamCursor(),
        C::VerticalText => NSCursor::IBeamCursorForVerticalLayout(),
        C::Crosshair => NSCursor::crosshairCursor(),
        C::Grab | C::Move | C::AllScroll => NSCursor::openHandCursor(),
        C::Grabbing => NSCursor::closedHandCursor(),
        C::NotAllowed | C::NoDrop => NSCursor::operationNotAllowedCursor(),
        C::Copy => NSCursor::dragCopyCursor(),
        C::Alias => NSCursor::dragLinkCursor(),
        C::ContextMenu => NSCursor::contextualMenuCursor(),
        C::ColResize | C::EwResize => NSCursor::resizeLeftRightCursor(),
        C::RowResize | C::NsResize => NSCursor::resizeUpDownCursor(),
        C::EResize => NSCursor::resizeRightCursor(),
        C::WResize => NSCursor::resizeLeftCursor(),
        C::NResize => NSCursor::resizeUpCursor(),
        C::SResize => NSCursor::resizeDownCursor(),
        _ => NSCursor::arrowCursor(),
    };
    ns_cursor.set();
}

impl Surfaces {
    pub fn new(window: &winit::window::Window, router: Router) -> Result<Self, String> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let mtm = MainThreadMarker::new().ok_or("native views need the main thread")?;
        let handle = window.window_handle().map_err(|error| error.to_string())?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return Err("not an AppKit window".into());
        };
        // SAFETY: winit's content view, alive while its window is.
        let parent: Retained<NSView> =
            unsafe { Retained::retain(handle.ns_view.as_ptr().cast()) }.ok_or("no content view")?;
        let parent_key = Retained::as_ptr(&parent) as usize;
        watch_pointer();
        watch_modifiers();
        let overlay_root = CALayer::new();
        no_actions(&overlay_root);
        let overlay_host = CALayer::new();
        no_actions(&overlay_host);
        overlay_host.setHidden(true);
        overlay_root.addSublayer(&overlay_host);
        // SAFETY: NSView's designated initializer on a fresh allocation.
        let overlay_view: Retained<OverlayView> = unsafe {
            let view: Retained<OverlayView> =
                msg_send![mtm.alloc::<OverlayView>(), initWithFrame: parent.bounds()];
            // Layer-hosting: our layer, set before it wants one.
            view.setLayer(Some(&overlay_root));
            view.setWantsLayer(true);
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            if hide_idle_overlay_views() {
                view.setHidden(true);
            }
            view
        };
        let shield = DragShield::new(mtm, parent.bounds());
        shield.set_shielding(crate::native_drag::handed_off());
        let transaction = Transaction::begin();
        parent.addSubview(&overlay_view);
        parent.addSubview(&shield);
        drop(transaction);
        SHIELDS.with(|shields| shields.borrow_mut().push(shield.clone()));
        let shared = Rc::new(RefCell::new(Shared {
            parent: Some(parent.clone()),
            overlay_view: Some(overlay_view.clone()),
            overlay_host: Some(overlay_host.clone()),
            zoom: 1.,
            ..Default::default()
        }));
        Ok(Self {
            mtm,
            parent,
            router: {
                let router = Rc::new(router);
                ROUTERS.with(|routers| {
                    let mut routers = routers.borrow_mut();
                    routers.retain(|(_, weak)| weak.strong_count() > 0);
                    routers.push((parent_key, Rc::downgrade(&router)));
                });
                router
            },
            clips: Vec::new(),
            backdrops: Vec::new(),
            overlay_view,
            shield,
            overlay_root,
            overlay_host,
            last_scale: None,
            overlay_shown: None,
            focus: None,
            zgx_focus: None,
            shared,
            zoom: 1.,
        })
    }
    pub fn router(&self) -> &Router {
        &self.router
    }
    /// The layer the overlay renderer presents into.
    pub fn overlay_host(&self, scale: f32) -> Retained<CALayer> {
        self.overlay_host.setContentsScale(scale as CGFloat);
        self.overlay_root.setContentsScale(scale as CGFloat);
        self.overlay_host.clone()
    }
    /// Whether `split` moves anything native relative to `previous`.
    pub fn differs(&self, split: &PlaneSplit, previous: &PlaneSplit) -> bool {
        split.natives() != previous.natives() || split.backdrops() != previous.backdrops()
    }
    /// Show the overlay layer at `rect`, or hide it.
    pub fn show_overlay(&mut self, rect: Option<Rect>) {
        let rect = if no_overlay_plane() { None } else { rect };
        let down = top_down(&self.overlay_root);
        let height = self.overlay_root.bounds().size.height as f32;
        let key = (rect, down, height);
        if self.overlay_shown == Some(key) {
            return;
        }
        self.overlay_shown = Some(key);
        match rect {
            None => {
                self.overlay_host.setHidden(true);
                if hide_idle_overlay_views() {
                    self.overlay_view.setHidden(true);
                }
            }
            Some(rect) => {
                if hide_idle_overlay_views() {
                    self.overlay_view.setHidden(false);
                }
                self.overlay_host.setFrame(in_space(rect, height, down));
                // The presenting layers fill it exactly. Autoresizing alone
                // drifts: it applies each change's delta to their old frames,
                // and a host resized more than once before they are laid out
                // leaves them taller than it, the plane's paint stretched and
                // shifted.
                let bounds = self.overlay_host.bounds();
                // SAFETY: the layer's live sublayer list, which setting
                // frames does not change while it is walked.
                if let Some(layers) = unsafe { self.overlay_host.sublayers() } {
                    for layer in layers.iter() {
                        layer.setFrame(bounds);
                        if let Some(tiles) = unsafe { layer.sublayers() } {
                            for tile in tiles.iter() {
                                tile.setFrame(bounds);
                            }
                        }
                    }
                }
                self.overlay_host.setHidden(false);
            }
        }
    }
    /// Move native views and backdrops to `split`'s placements.
    pub fn apply(&mut self, natives: &NativeViews, split: &PlaneSplit) {
        let bounds = self.parent.bounds();
        // Even with unchanged point geometry, realign fractional native
        // frames when the window moves to a display with a different scale.
        let scale = self.parent.window().map(|window| window.backingScaleFactor());
        if self.last_scale != scale {
            self.last_scale = scale;
            for (_, clip) in &mut self.clips {
                clip.placed = None;
            }
        }
        // The overlay stays the window's size.
        if self.overlay_view.frame() != bounds {
            self.overlay_view.setFrame(bounds);
        }
        // Unmounted: their cuts go (pages stay with their controllers). A
        // view with keyboard focus that is mounted again elsewhere (its node
        // rebuilt) gets it back once placed.
        // The split's mounts alone: one node a page, the one that shows
        // (`NativeViews::shown_nodes`); a page's other nodes get no clip to
        // take its view into. One that paints nothing now, or never has,
        // keeps its view in the window, hidden.
        let views: Vec<_> = natives
            .views()
            .into_iter()
            .filter(|(node, _)| split.mounts().contains(node))
            .collect();
        let mut order_changed = false;
        let mut refocus: Option<Retained<NSView>> = None;
        self.clips.retain(|(node, clip)| {
            let kept = views.iter().any(|(other, _)| other == node);
            if !kept {
                if let Some(content) = clip.held() {
                    if has_focus(content) {
                        refocus = Some(content.clone());
                    }
                    content.removeFromSuperview();
                }
                clip.outer().removeFromSuperview();
                order_changed = true;
            }
            kept
        });
        for (node, content) in &views {
            // Only the platform container lends us its layer. WebKit, terminal
            // and glass backends own their layers and the innermost cut's fill.
            let mode = if matches!(content, NativeContent::Platform(_)) { clip_mode() } else { ClipMode::Legacy };
            if !self.clips.iter().any(|(other, _)| other == node) {
                let clip = self.clip(*node, &bounds, mode);
                self.clips.push((*node, clip));
                order_changed = true;
            }
            let clip = &mut self
                .clips
                .iter_mut()
                .find(|(other, _)| other == node)
                .unwrap()
                .1;
            // Mount what it shows (a page or a terminal is made on first mount),
            // its content at the window's zoom and the zoomed nodes' around it.
            let painted = split.is_native(*node);
            if painted {
                clip.zoom = f64::from(split.native_zoom(*node));
            }
            let zoom = self.zoom * clip.zoom;
            let inner: Retained<NSView> =
                Retained::into_super(clip.cuts.last().unwrap().view.clone());
            // Shown by another window while it paints nothing here: left
            // there, as that window has it.
            let elsewhere = |view: &NSView| !painted && held_elsewhere(view, &inner);
            let mut term = None;
            let (mut view, mut web): (Option<Retained<NSView>>, Option<zgx::web_view::WebView>) =
                match content {
                    // A closed page shows nothing (and gets no new page).
                    NativeContent::Web(web) if web.is_closed() => (None, Some(web.clone())),
                    NativeContent::Web(web) => {
                        let backend = webkit::backend(web, self.mtm);
                        let page =
                            backend
                                .as_any()
                                .downcast_ref::<webkit::MacWebView>()
                                .map(|page| {
                                    if !elsewhere(page.view()) {
                                        page.set_window_zoom(zoom);
                                    }
                                    page.view().retain()
                                });
                        (page, Some(web.clone()))
                    }
                    NativeContent::Terminal(terminal) => {
                        term = Some(terminal.clone());
                        let zoom = |view: &NSView| (!elsewhere(view)).then_some(zoom);
                        (Self::terminal_view(terminal, zoom, self.mtm), None)
                    }
                    NativeContent::Platform(view) => {
                        (view.downcast_ref::<Retained<NSView>>().cloned(), None)
                    }
                    NativeContent::Glass(pane) => (glass_view(pane, self.mtm), None),
                };
            if view.as_deref().is_some_and(elsewhere) {
                (view, web, term) = (None, None, None);
            }
            let held = |view: &NSView| {
                // SAFETY: as in `held_elsewhere`.
                unsafe { view.superview() }.is_some_and(|parent| std::ptr::eq(&*parent, &*inner))
            };
            let same = match (&clip.content, &view) {
                (Some(a), Some(b)) => std::ptr::eq(&**a, &**b),
                (None, None) => true,
                _ => false,
            };
            if !same || view.as_deref().is_some_and(|view| !held(view)) {
                if clip.background.take().is_some()
                    && let Some(layer) = inner.layer()
                {
                    layer.setBackgroundColor(None);
                }
                if let Some(old) = &clip.content
                    && held(old)
                {
                    old.removeFromSuperview();
                }
                if let Some(view) = &view {
                    // Moving a view out of its window drops first responder
                    // without asking it to resign: keep it where it was.
                    if has_focus(view) {
                        refocus = Some(view.clone());
                    }
                    view.removeFromSuperview();
                    inner.addSubview(view);
                }
                clip.content = view;
                clip.placed = None;
                clip.content_clip = None;
            }
            clip.web = web;
            clip.term = term;
            Self::place(self.mtm, *node, clip, &bounds, split.native(*node).cloned(), mode);
        }
        // Pages in paint order, under backdrops and the overlay.
        let mut ordered: Vec<(usize, usize, NodeId)> = self
            .clips
            .iter()
            .enumerate()
            .map(|(index, (node, clip))| {
                (
                    clip.placed.as_ref().map_or(usize::MAX, |p| p.order),
                    index,
                    *node,
                )
            })
            .collect();
        ordered.sort_by_key(|(order, index, _)| (*order, *index));
        let wanted: Vec<NodeId> = ordered.iter().map(|(_, _, node)| *node).collect();
        let current: Vec<NodeId> = self.clips.iter().map(|(node, _)| *node).collect();
        if order_changed || wanted != current {
            self.clips
                .sort_by_key(|(node, _)| wanted.iter().position(|other| other == node));
            for (_, clip) in &self.clips {
                let above: Retained<NSView> = match self.backdrops.first() {
                    Some(backdrop) => Retained::into_super(backdrop.cuts[0].view.clone()),
                    None => Retained::into_super(self.overlay_view.clone()),
                };
                self.parent.addSubview_positioned_relativeTo(
                    clip.outer(),
                    NSWindowOrderingMode::Below,
                    Some(&above),
                );
            }
        }
        if let Some(view) = refocus
            && let Some(window) = view.window()
        {
            window.makeFirstResponder(Some(&view));
        }
        self.apply_backdrops(split.backdrops(), &bounds);
        let mut shared = self.shared.borrow_mut();
        shared.clips = self
            .clips
            .iter()
            .map(|(node, clip)| {
                (
                    *node,
                    clip.cuts.iter().map(|cut| cut.view.clone()).collect(),
                    clip.content.clone(),
                )
            })
            .collect();
        shared.backdrops = self
            .backdrops
            .iter()
            .map(|b| {
                (
                    b.cuts.iter().map(|cut| cut.view.clone()).collect(),
                    b.view.clone(),
                )
            })
            .collect();
    }
    /// Nested cuts: each next inside the one before, all the window's size.
    fn cuts(
        &self,
        levels: usize,
        frame: &NSRect,
        node: Option<NodeId>,
        outer: Role,
        inner: Role,
    ) -> Vec<Cut> {
        let mut cuts: Vec<Cut> = Vec::with_capacity(levels);
        for level in 0..levels {
            let (role, router) = match level {
                0 => (outer, (outer == Role::Route).then(|| self.router.clone())),
                _ => (inner, None),
            };
            let cut = Cut::new(self.mtm, *frame, node, role, router);
            if let Some(parent) = cuts.last() {
                parent.view.addSubview(&cut.view);
            }
            cuts.push(cut);
        }
        cuts
    }
    /// A terminal's view: its Ghostty surface (made on first mount), or
    /// none without the `ghostty` feature or once it closed.
    #[allow(unused_variables)]
    /// `term`'s view, following the window's `zoom` where it gives one.
    fn terminal_view(
        term: &zgx::terminal::Terminal,
        zoom: impl Fn(&NSView) -> Option<f64>,
        mtm: MainThreadMarker,
    ) -> Option<Retained<NSView>> {
        #[cfg(feature = "ghostty")]
        {
            let backend = super::ghostty::backend(term, mtm)?;
            backend
                .as_any()
                .downcast_ref::<super::ghostty::MacTerminal>()
                .map(|terminal| {
                    if let Some(zoom) = zoom(terminal.view()) {
                        terminal.set_zoom(zoom);
                    }
                    terminal.view().retain()
                })
        }
        #[cfg(not(feature = "ghostty"))]
        {
            let _ = (term, zoom, mtm);
            None
        }
    }
    /// Follow the window's zoom (`Ui::zoom`): placements come in its points
    /// (`PlaneSplit::zoomed`), terminals and pages take it in `apply`.
    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom as f64;
        self.router.zoom.set(zoom);
        self.shared.borrow_mut().zoom = zoom;
    }
    fn clip(&self, node: NodeId, bounds: &NSRect, mode: ClipMode) -> Clip {
        // Legacy keeps 4 nested cut views up front; all other modes start with 1 routing
        // cut view and only allocate inner cut views if a frame needs 2+ simultaneous masks.
        let levels = if mode == ClipMode::Legacy {
            NATIVE_CUTS
        } else {
            1
        };
        Clip {
            cuts: self.cuts(levels, bounds, Some(node), Role::Route, Role::Inner),
            content: None,
            web: None,
            term: None,
            placed: None,
            background: None,
            zoom: 1.,
            content_clip: None,
            inner_bounds_clip: None,
        }
    }
    /// Adjust `clip.cuts` to hold exactly `wanted` (1..=`NATIVE_CUTS`) nested cut views,
    /// reparenting `clip.content` into the innermost cut while keeping keyboard focus intact.
    fn ensure_cut_depth(mtm: MainThreadMarker, node: NodeId, clip: &mut Clip, bounds: &NSRect, wanted: usize) {
        let wanted = wanted.clamp(1, NATIVE_CUTS);
        if clip.cuts.len() == wanted {
            return;
        }
        // The page container isn't necessarily the responder. Keep the
        // actual focused descendant across a clip-depth change.
        let refocus = clip.content.as_ref().and_then(|content| {
            content.window()?.firstResponder()?.downcast::<NSView>().ok()
                .filter(|responder| responder.isDescendantOf(content))
        });
        if let Some(content) = &clip.content {
            content.removeFromSuperview();
            clip.content_clip = None;
        }
        while clip.cuts.len() > wanted {
            let extra = clip.cuts.pop().unwrap();
            extra.view.removeFromSuperview();
        }
        while clip.cuts.len() < wanted {
            let cut = Cut::new(mtm, *bounds, Some(node), Role::Inner, None);
            clip.cuts.last().unwrap().view.addSubview(&cut.view);
            clip.cuts.push(cut);
        }
        if let Some(content) = &clip.content {
            clip.inner().addSubview(content);
            if let Some(focused) = refocus
                && let Some(window) = focused.window()
            {
                window.makeFirstResponder(Some(&focused));
            }
        }
    }
    fn set_content_clip(clip: &mut Clip, radius: f32, corner_mask: usize, masks_to_bounds: bool) {
        let key = (radius.to_bits(), corner_mask, masks_to_bounds);
        if clip.content_clip == Some(key) {
            return;
        }
        let Some(layer) = clip.content.as_ref().and_then(|content| content.layer()) else {
            return;
        };
        clip.content_clip = Some(key);
        layer.setCornerRadius(radius as CGFloat);
        // SAFETY: `setMaskedCorners:` is a standard macOS 10.13+ `CALayer` property taking `CACornerMask` (NSUInteger).
        unsafe {
            let _: () = msg_send![&*layer, setMaskedCorners: corner_mask];
        }
        layer.setMasksToBounds(masks_to_bounds);
        if page_opaque() {
            layer.setOpaque(true);
        }
    }
    fn clear_inner_bounds_clip(clip: &mut Clip, bounds: &NSRect) {
        if clip.inner_bounds_clip.take().is_none() {
            return;
        }
        if let Some(cut1) = clip.cuts.get(1) {
            if cut1.view.frame() != *bounds {
                cut1.view.setFrame(*bounds);
            }
            if let Some(layer) = cut1.view.layer() {
                layer.setCornerRadius(0.);
                unsafe {
                    let _: () = msg_send![&*layer, setMaskedCorners: CA_ALL_CORNERS];
                }
                layer.setMasksToBounds(false);
            }
        }
        clip.placed = None;
    }
    fn place(
        mtm: MainThreadMarker,
        node: NodeId,
        clip: &mut Clip,
        bounds: &NSRect,
        placement: Option<NativePlacement>,
        mode: ClipMode,
    ) {
        let visible = placement
            .as_ref()
            .and_then(|p| p.visible())
            .filter(|_| clip.content.is_some());
        let (Some(placement), Some(visible)) = (placement, visible) else {
            if !clip.outer().isHidden() {
                // Hidden: keyboard focus leaves it.
                if let Some(web) = &clip.web
                    && web.focused()
                {
                    web.blur();
                }
                if let Some(term) = &clip.term
                    && term.focused()
                {
                    term.blur();
                }
                clip.outer().setHidden(true);
            }
            clip.placed = None;
            return;
        };
        if mode == ClipMode::Legacy {
            Self::clear_inner_bounds_clip(clip, bounds);
            Self::ensure_cut_depth(mtm, node, clip, bounds, NATIVE_CUTS);
        }
        for (i, cut) in clip.cuts.iter().enumerate() {
            if i == 1 && clip.inner_bounds_clip.is_some() {
                continue;
            }
            if cut.view.frame() != *bounds {
                cut.view.setFrame(*bounds);
            }
        }
        // WebKit fills tiles a size change exposes a frame later: under them,
        // the page's own background rather than the window's.
        if let Some(web) = &clip.web
            && let Some(backend) = web.backend()
            && let Some(page) = backend.as_any().downcast_ref::<webkit::MacWebView>()
            && !page.transparent()
            && let Some(layer) = clip.inner().layer()
        {
            let color = page.under_page_color();
            if clip
                .background
                .as_ref()
                .is_none_or(|old| !old.isEqual(Some(&color)))
            {
                layer.setBackgroundColor(Some(&color.CGColor()));
                clip.background = Some(color);
            }
        }
        if clip.placed.as_ref() != Some(&placement)
            && clip.outer().alphaValue() != placement.opacity as f64
        {
            clip.outer().setAlphaValue(placement.opacity as f64);
        }
        let (w, h) = placement.size;
        let scaled = w > 0.
            && h > 0.
            && ((placement.frame.width / w - 1.).abs() > 1e-3
                || (placement.frame.height / h - 1.).abs() > 1e-3);
        match mode {
            ClipMode::None => {
                Self::clear_inner_bounds_clip(clip, bounds);
                Self::ensure_cut_depth(mtm, node, clip, bounds, 1);
                for cut in &mut clip.cuts {
                    cut.cut(None);
                }
                Self::set_content_clip(clip, 0., CA_ALL_CORNERS, false);
            }
            ClipMode::RectMask => {
                // Diagnostic arm: one rectangular CALayer.mask on Cut 0, no content rounding.
                Self::clear_inner_bounds_clip(clip, bounds);
                Self::ensure_cut_depth(mtm, node, clip, bounds, 1);
                Self::set_content_clip(clip, 0., CA_ALL_CORNERS, false);
                clip.cuts[0].cut(Some(Shape::Rect(visible)));
            }
            ClipMode::RectBounds => {
                // Diagnostic arm: no mask object, native rectangular masksToBounds on content.
                Self::clear_inner_bounds_clip(clip, bounds);
                Self::ensure_cut_depth(mtm, node, clip, bounds, 1);
                for cut in &mut clip.cuts {
                    cut.cut(None);
                }
                Self::set_content_clip(clip, 0., CA_ALL_CORNERS, true);
            }
            ClipMode::Legacy => {
                let shapes = shapes(visible, &placement.rounded, clip.cuts.len());
                for (cut, shape) in clip.cuts.iter_mut().zip(shapes) {
                    cut.cut(shape);
                }
            }
            ClipMode::Native => {
                let shapes = shapes(visible, &placement.rounded, NATIVE_CUTS);
                let active: Vec<Shape> = shapes.iter().copied().flatten().collect();
                enum NativePlan {
                    Single(f32, usize, bool),
                    Double((f32, usize), (f32, usize)),
                    Fallback,
                }
                let plan = if !scaled
                    && clip.background.is_none()
                    && rect_close(visible, placement.frame)
                    && active.len() <= 1
                {
                    let content_layer = clip.content.as_ref().and_then(|c| c.layer());
                    match (active.first().copied(), content_layer) {
                        (None, Some(_)) => NativePlan::Single(0., CA_ALL_CORNERS, false),
                        (Some(Shape::Rect(rect)), Some(_)) if rect_close(rect, placement.frame) => {
                            NativePlan::Single(0., CA_ALL_CORNERS, true)
                        }
                        (Some(Shape::Round(round)), Some(layer))
                            if rect_close(round.rect, placement.frame) =>
                        {
                            let down = top_down(&layer);
                            if let Some((r, mask)) = uniform_corner_mask(round.radii, down) {
                                NativePlan::Single(r, mask, r > 0.01)
                            } else if let Some((first, second)) =
                                two_radius_corner_masks(round.radii, down)
                            {
                                NativePlan::Double(first, second)
                            } else {
                                NativePlan::Fallback
                            }
                        }
                        _ => NativePlan::Fallback,
                    }
                } else {
                    NativePlan::Fallback
                };
                match plan {
                    NativePlan::Single(radius, mask, masks_to_bounds) => {
                        Self::clear_inner_bounds_clip(clip, bounds);
                        Self::ensure_cut_depth(mtm, node, clip, bounds, 1);
                        for cut in &mut clip.cuts {
                            cut.cut(None);
                        }
                        Self::set_content_clip(clip, radius, mask, masks_to_bounds);
                    }
                    NativePlan::Double((r1, m1), (r2, m2)) => {
                        Self::ensure_cut_depth(mtm, node, clip, bounds, 2);
                        for cut in &mut clip.cuts {
                            cut.cut(None);
                        }
                        let aligned = clip.cuts[0].view.backingAlignedRect_options(
                            ns(placement.frame),
                            NSAlignmentOptions::AlignAllEdgesNearest,
                        );
                        if clip.cuts[1].view.frame() != aligned {
                            clip.cuts[1].view.setFrame(aligned);
                        }
                        // A cut's layer can be flipped relative to the
                        // embedded NSView. Each mask uses its own layer space.
                        let m1 = match (clip.cuts[1].view.layer(), clip.content.as_ref().and_then(|v| v.layer())) {
                            (Some(inner), Some(content)) if top_down(&inner) != top_down(&content) =>
                                ((m1 & 3) << 2) | ((m1 & 12) >> 2),
                            _ => m1,
                        };
                        let inner_key = (r1.to_bits(), m1);
                        if clip.inner_bounds_clip != Some(inner_key)
                            && let Some(layer) = clip.cuts[1].view.layer()
                        {
                            clip.inner_bounds_clip = Some(inner_key);
                            layer.setCornerRadius(r1 as CGFloat);
                            unsafe {
                                let _: () = msg_send![&*layer, setMaskedCorners: m1];
                            }
                            layer.setMasksToBounds(true);
                        }
                        if let Some(content) = &clip.content {
                            let local = NSRect::new(NSPoint::new(0., 0.), aligned.size);
                            if content.frame() != local {
                                content.setFrame(local);
                            }
                            if clip.placed.as_ref() != Some(&placement)
                                && let Some(layer) = content.layer()
                            {
                                layer.setAffineTransform(CGAffineTransform {
                                    a: 1.,
                                    b: 0.,
                                    c: 0.,
                                    d: 1.,
                                    tx: 0.,
                                    ty: 0.,
                                });
                            }
                        }
                        Self::set_content_clip(clip, r2, m2, true);
                    }
                    NativePlan::Fallback => {
                        Self::clear_inner_bounds_clip(clip, bounds);
                        Self::ensure_cut_depth(mtm, node, clip, bounds, active.len().max(1));
                        // A remounted platform view can still carry its old
                        // layer clip even though this cut has no cached key.
                        Self::set_content_clip(clip, 0., CA_ALL_CORNERS, false);
                        for (cut, shape) in clip.cuts.iter_mut().zip(shapes) {
                            cut.cut(shape);
                        }
                    }
                }
            }
        }
        // Size the view once, after choosing its final parent. Setting the
        // frame sooner can send redundant AppKit resize and layer updates.
        if clip.placed.as_ref() != Some(&placement)
            && clip.inner_bounds_clip.is_none()
            && let Some(content) = &clip.content
        {
            draw_scaled(content, clip.inner(), &placement);
        }
        clip.placed = Some(placement);
        if clip.outer().isHidden() {
            clip.outer().setHidden(false);
        }
    }
    fn apply_backdrops(&mut self, placements: &[BackdropPlacement], bounds: &NSRect) {
        while self.backdrops.len() > placements.len() {
            let backdrop = self.backdrops.pop().unwrap();
            backdrop.cuts[0].view.removeFromSuperview();
        }
        while self.backdrops.len() < placements.len() {
            let cuts = self.cuts(BACKDROP_CUTS, bounds, None, Role::Passive, Role::Passive);
            // SAFETY: NSView's designated initializer, on a fresh
            // allocation with its ivars set.
            let view: Retained<BackdropView> = unsafe {
                let object = self.mtm.alloc::<BackdropView>().set_ivars(BackdropState {
                    radius: Cell::new(-1.),
                });
                msg_send![super(object), initWithFrame: NSRect::ZERO]
            };
            view.setWantsLayer(true);
            if let Some(layer) = view.layer() {
                no_actions(&layer);
            }
            cuts.last().unwrap().view.addSubview(&view);
            for cut in &cuts[1..] {
                cut.view.setHidden(false);
            }
            self.parent.addSubview_positioned_relativeTo(
                &cuts[0].view,
                NSWindowOrderingMode::Below,
                Some(&self.overlay_view),
            );
            self.backdrops.push(Backdrop {
                cuts,
                view,
                own: None,
                ramp: None,
                ramp_x: None,
                placed: None,
            });
        }
        for (backdrop, placement) in self.backdrops.iter_mut().zip(placements) {
            let Some(visible) = placement.visible() else {
                backdrop.cuts[0].view.setHidden(true);
                backdrop.placed = Some(placement.clone());
                continue;
            };
            for cut in &backdrop.cuts {
                if cut.view.frame() != *bounds {
                    cut.view.setFrame(*bounds);
                }
            }
            for (cut, shape) in
                backdrop
                    .cuts
                    .iter_mut()
                    .zip(shapes(visible, &placement.rounded, BACKDROP_CUTS))
            {
                cut.cut(shape);
            }
            if backdrop.cuts[0].view.isHidden() {
                backdrop.cuts[0].view.setHidden(false);
            }
            if backdrop.placed.as_ref() == Some(placement) {
                continue;
            }
            backdrop.view.setFrame(ns(placement.rect));
            backdrop.cuts[0]
                .view
                .setAlphaValue(placement.opacity as f64);
            let Some(layer) = backdrop.view.layer() else {
                continue;
            };
            let radius = placement.sigma as f64;
            if backdrop.view.ivars().radius.replace(radius) != radius {
                // Filters are copied into the render tree: a changed value
                // takes a new filter.
                // SAFETY: CAFilter is Core Animation's private filter class
                // (`class!` panics if it is gone): `+filterWithType:` returns
                // one autoreleased, which `Retained` retains, and it takes
                // its inputs by key-value coding. `setFilters:` takes an
                // NSArray of them.
                unsafe {
                    let filter: Retained<NSObject> = msg_send![
                        objc2::class!(CAFilter),
                        filterWithType: &*NSString::from_str("gaussianBlur")
                    ];
                    let value = objc2_foundation::NSNumber::new_f64(radius);
                    let yes = objc2_foundation::NSNumber::new_bool(true);
                    let _: () = msg_send![&*filter, setValue: &*value, forKey: &*NSString::from_str("inputRadius")];
                    let _: () = msg_send![&*filter, setValue: &*yes, forKey: &*NSString::from_str("inputNormalizeEdges")];
                    let filters = objc2_foundation::NSArray::from_retained_slice(&[filter]);
                    let _: () = msg_send![&*layer, setFilters: &*filters];
                }
            }
            // Its edge ramp: a vertical gradient masking the blur in from
            // nothing at the top and bottom edges over `fade` points, as the
            // GPU's own backdrop filter ramps its sigma (blur.wgsl), so the
            // band has no visible edge. Set as the layer's mask, or as the
            // shape mask's own mask when the corners need one.
            let size = layer.bounds().size;
            let ramp = if placement.fade > 0. && placement.rect.height > 0. {
                let ramp = backdrop.ramp.get_or_insert_with(|| {
                    let ramp = CAGradientLayer::new();
                    no_actions(&ramp);
                    ramp.setStartPoint(CGPoint::new(0.5, 0.));
                    ramp.setEndPoint(CGPoint::new(0.5, 1.));
                    ramp
                });
                ramp.setFrame(CGRect::new(CGPoint::new(0., 0.), size));
                let (colors, locations) = ramp_stops(placement.fade / placement.rect.height);
                let colors: Vec<&AnyObject> = colors
                    .iter()
                    .map(|color| {
                        let color: &objc2_core_foundation::CFType = color;
                        color.as_ref()
                    })
                    .collect();
                // SAFETY: `colors` takes an NSArray of CGColors (toll-free
                // bridged objects).
                unsafe { ramp.setColors(Some(&NSArray::from_slice(&colors))) };
                ramp.setLocations(Some(&NSArray::from_retained_slice(&locations)));
                // Across too: a mask's own mask multiplies it.
                if placement.rect.width > 0. {
                    let ramp_x = backdrop.ramp_x.get_or_insert_with(|| {
                        let ramp = CAGradientLayer::new();
                        no_actions(&ramp);
                        ramp.setStartPoint(CGPoint::new(0., 0.5));
                        ramp.setEndPoint(CGPoint::new(1., 0.5));
                        ramp
                    });
                    ramp_x.setFrame(CGRect::new(CGPoint::new(0., 0.), size));
                    let (colors, locations) = ramp_stops(placement.fade / placement.rect.width);
                    let colors: Vec<&AnyObject> = colors
                        .iter()
                        .map(|color| {
                            let color: &objc2_core_foundation::CFType = color;
                            color.as_ref()
                        })
                        .collect();
                    // SAFETY: as above.
                    unsafe { ramp_x.setColors(Some(&NSArray::from_slice(&colors))) };
                    ramp_x.setLocations(Some(&NSArray::from_retained_slice(&locations)));
                    // SAFETY: a mask must have no superlayer: this one is only
                    // ever the ramp's mask.
                    unsafe { ramp.setMask(Some(ramp_x)) };
                }
                Some(ramp.clone())
            } else {
                backdrop.ramp = None;
                backdrop.ramp_x = None;
                None
            };
            let ramp: Option<&CALayer> = ramp.as_deref().map(|ramp| &**ramp);
            // Its own corners: its layer's radius, or a shape when uneven.
            let radii = placement.radii;
            if radii.iter().all(|r| (r - radii[0]).abs() < 0.01) {
                // SAFETY: a mask must have no superlayer: the ramp is only
                // ever a mask here.
                unsafe { layer.setMask(ramp) };
                backdrop.own = None;
                layer.setCornerRadius(radii[0] as CGFloat);
                layer.setMasksToBounds(true);
            } else {
                layer.setCornerRadius(0.);
                let mask = backdrop.own.get_or_insert_with(|| {
                    let mask = Retained::into_super(CAShapeLayer::new());
                    no_actions(&mask);
                    mask
                });
                let down = top_down(&layer);
                mask.setFrame(CGRect::new(CGPoint::new(0., 0.), size));
                let shape = mask.downcast_ref::<CAShapeLayer>().expect("a shape");
                shape.setPath(Some(&rounded_path(
                    (placement.rect.width, placement.rect.height),
                    radii,
                    down,
                )));
                // SAFETY: as above; the ramp masks the shape, which masks
                // the layer.
                unsafe {
                    shape.setMask(ramp);
                    layer.setMask(Some(mask));
                }
            }
            backdrop.placed = Some(placement.clone());
        }
    }
    /// Agree zgx's focus with AppKit's first responder (see `NativeHost::sync_focus`).
    pub fn sync_focus(&mut self, ui: &Ui, natives: &NativeViews) {
        self.follow_zgx_focus(ui, natives);
        let responder = self
            .parent
            .window()
            .and_then(|window| window.firstResponder())
            .and_then(|responder| responder.downcast::<NSView>().ok());
        let focused = responder.and_then(|responder| {
            self.clips.iter().find_map(|(node, clip)| {
                clip.content
                    .as_ref()
                    .filter(|content| responder.isDescendantOf(content))
                    .map(|_| *node)
            })
        });
        if focused == self.focus {
            return;
        }
        let previous = std::mem::replace(&mut self.focus, focused);
        for (node, clip) in &self.clips {
            let has = focused == Some(*node);
            if let Some(web) = &clip.web
                && web.focused() != has
            {
                web.update_state(|state| state.focused = has);
            }
            if let Some(term) = &clip.term
                && term.focused() != has
            {
                term.update_state(|state| state.focused = has);
            }
        }
        match focused {
            // A click in the page, or the page focusing itself.
            Some(node) if ui.input.focused() != Some(node) && natives.contains(node) => {
                ui.input.focus(&ui.scene, Some(node));
            }
            // AppKit moved focus away (a click on zgx content).
            None if previous.is_some() && ui.input.focused() == previous => {
                ui.input.focus(&ui.scene, None);
            }
            _ => {}
        }
        self.zgx_focus = ui.input.focused();
    }
    /// A host's own view (`NativeContent::Platform`) has no controller to
    /// take focus as a page's does: when zgx moved focus onto its node, it
    /// becomes first responder, and when zgx moved focus off it while it
    /// held AppKit's, the window's content view takes it back.
    fn follow_zgx_focus(&mut self, ui: &Ui, natives: &NativeViews) {
        let now = ui.input.focused();
        if now == self.zgx_focus {
            return;
        }
        self.zgx_focus = now;
        let Some(window) = self.parent.window() else {
            return;
        };
        let platform = |node: NodeId| {
            matches!(natives.content(node), Some(NativeContent::Platform(_)))
                .then(|| {
                    self.clips
                        .iter()
                        .find(|(other, _)| *other == node)
                        .and_then(|(_, clip)| clip.content.clone())
                })
                .flatten()
        };
        if let Some(view) = now.and_then(platform) {
            if !has_focus(&view) {
                window.makeFirstResponder(Some(&view));
            }
        } else if let Some(view) = self.focus.and_then(platform)
            && has_focus(&view)
        {
            window.makeFirstResponder(Some(&self.parent));
        }
    }
    /// Let `diagnostics` read these surfaces.
    pub fn report_to(&self, diagnostics: &NativeDiagnostics) {
        *diagnostics.0.borrow_mut() = Rc::downgrade(&self.shared);
    }
}
impl Drop for Surfaces {
    fn drop(&mut self) {
        let transaction = Transaction::begin();
        for (_, clip) in &self.clips {
            if let Some(content) = clip.held() {
                content.removeFromSuperview();
            }
            clip.outer().removeFromSuperview();
        }
        for backdrop in &self.backdrops {
            backdrop.cuts[0].view.removeFromSuperview();
        }
        self.overlay_view.removeFromSuperview();
        self.shield.removeFromSuperview();
        drop(transaction);
        SHIELDS.with(|shields| {
            shields
                .borrow_mut()
                .retain(|shield| Retained::as_ptr(shield) != Retained::as_ptr(&self.shield))
        });
    }
}

/// Live AppKit state of a window's native views, read back for fixtures and
/// diagnostics: what is actually where, in window coordinates (y down) in
/// zgx's points (AppKit's over the window's zoom). Clones share it; it reads nothing until the window first shows a native view.
#[derive(Clone, Default)]
pub struct NativeDiagnostics(Rc<RefCell<Weak<RefCell<Shared>>>>);
/// A native view as AppKit has it.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeViewReport {
    /// The scene node it shows.
    pub node: NodeId,
    /// Whether AppKit hides it.
    pub hidden: bool,
    /// Its outermost cut's opacity.
    pub alpha: f64,
    /// The native view's frame in the window.
    pub frame: Option<Rect>,
    /// Each cut's mask in the window: its box and corner radius (a shape
    /// mask reports radius -1).
    pub masks: Vec<(Rect, f64)>,
    /// Its outermost cut's subview index in the content view (paint order).
    pub index: usize,
}
/// A backdrop blur's view as AppKit has it.
#[derive(Clone, Debug, PartialEq)]
pub struct BackdropReport {
    /// Whether AppKit hides it.
    pub hidden: bool,
    /// Its frame in the window.
    pub frame: Rect,
    /// Its opacity.
    pub alpha: f64,
    /// Its layer's corner radius (-1: a shape mask).
    pub corner_radius: f64,
    /// Masks of the cuts around it (its ancestors' clips), in the window.
    pub masks: Vec<(Rect, f64)>,
    /// Its outermost cut's subview index in the content view (paint order).
    pub index: usize,
    /// Its AppKit class.
    pub class: String,
    /// The blur's radius, as its filter holds it.
    pub blur: Option<f64>,
}
/// The materials behind the popup windows over `parent`'s window, as
/// `BackdropReport`s (`NativeDiagnostics::backdrops`).
fn popup_backdrops(parent: &NSView) -> Vec<BackdropReport> {
    let Some(window) = parent.window() else {
        return Vec::new();
    };
    crate::popup_window::popup_backdrops(window.windowNumber())
        .into_iter()
        .map(|(frame, radius)| BackdropReport {
            hidden: false,
            frame,
            alpha: 1.,
            corner_radius: radius as f64,
            masks: Vec::new(),
            index: usize::MAX,
            class: "NSVisualEffectView".into(),
            blur: None,
        })
        .collect()
}
fn masks_of(cuts: &[Retained<CutView>], zoom: f32) -> Vec<(Rect, f64)> {
    cuts.iter()
        .filter_map(|cut| {
            let layer = cut.layer()?;
            let mask = layer.mask()?;
            let rect = from_space(
                mask.frame(),
                layer.bounds().size.height as f32,
                top_down(&layer),
            );
            let radius = if mask.isKindOfClass(CAShapeLayer::class()) {
                -1.
            } else {
                mask.cornerRadius() / zoom as f64
            };
            let rect = unzoomed(rect, zoom);
            Some((rect, radius))
        })
        .collect()
}
fn index_in(parent: &NSView, view: &NSView) -> usize {
    parent
        .subviews()
        .iter()
        .position(|other| std::ptr::eq(&*other, view))
        .unwrap_or(usize::MAX)
}
impl NativeDiagnostics {
    fn with<R>(&self, f: impl FnOnce(&Shared) -> R) -> Option<R> {
        let shared = self.0.borrow().upgrade()?;
        let shared = shared.borrow();
        Some(f(&shared))
    }
    /// Each native view the window shows, in mount order.
    pub fn natives(&self) -> Vec<NativeViewReport> {
        self.with(|shared| {
            let parent = shared.parent.as_ref().unwrap();
            shared
                .clips
                .iter()
                .map(|(node, cuts, content)| {
                    let mut masks = masks_of(cuts, shared.zoom);
                    let frame = content.as_ref().map(|content| {
                        let frame = content.convertRect_toView(content.bounds(), Some(parent));
                        unzoomed(rect_of(frame), shared.zoom)
                    });
                    if masks.is_empty()
                        && let (Some(content), Some(frame)) = (content, frame)
                        && let Some(layer) = content.layer()
                        && layer.masksToBounds()
                    {
                        let r = layer.cornerRadius();
                        let masked: usize = unsafe { msg_send![&*layer, maskedCorners] };
                        let radius = if r > 0. && masked != CA_ALL_CORNERS {
                            -1.
                        } else {
                            r / shared.zoom as f64
                        };
                        masks.push((frame, radius));
                    }
                    NativeViewReport {
                        node: *node,
                        hidden: cuts[0].isHidden(),
                        alpha: cuts[0].alphaValue(),
                        frame,
                        masks,
                        index: index_in(parent, &cuts[0]),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
    }
    /// Each backdrop blur the window shows, and AppKit's material behind
    /// each translucent popup it shows in a window of its own (a menu past
    /// its edge): class `NSVisualEffectView`, above all of the window's
    /// (`index` `usize::MAX`).
    pub fn backdrops(&self) -> Vec<BackdropReport> {
        self.with(|shared| {
            let parent = shared.parent.as_ref().unwrap();
            shared
                .backdrops
                .iter()
                .map(|(cuts, view)| {
                    let layer = view.layer();
                    // SAFETY: CALayer's `filters` (an NSArray), its first
                    // CAFilter and that filter's `inputRadius` (an
                    // NSNumber, set in `apply_backdrops`): each unretained,
                    // used at once while the layer holds it, nil checked.
                    let blur = layer.as_ref().and_then(|layer| unsafe {
                        let filters: *mut AnyObject = msg_send![&**layer, filters];
                        let filter: *mut AnyObject = msg_send![filters.as_ref()?, firstObject];
                        let value: *mut AnyObject = msg_send![
                            filter.as_ref()?,
                            valueForKey: &*NSString::from_str("inputRadius")
                        ];
                        let value: f64 = msg_send![value.as_ref()?, doubleValue];
                        Some(value / shared.zoom as f64)
                    });
                    BackdropReport {
                        hidden: cuts[0].isHidden(),
                        frame: unzoomed(
                            rect_of(view.convertRect_toView(view.bounds(), Some(parent))),
                            shared.zoom,
                        ),
                        alpha: cuts[0].alphaValue(),
                        corner_radius: layer.as_ref().map_or(0., |layer| {
                            if layer.mask().is_some() {
                                -1.
                            } else {
                                layer.cornerRadius() / shared.zoom as f64
                            }
                        }),
                        masks: masks_of(cuts, shared.zoom),
                        index: index_in(parent, &cuts[0]),
                        class: layer
                            .map(|layer| layer.class().name().to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        blur,
                    }
                })
                .chain(popup_backdrops(parent))
                .collect()
        })
        .unwrap_or_default()
    }
    /// The overlay plane's layer frame in the window (y down), when shown,
    /// and the overlay view's subview index.
    pub fn overlay(&self) -> Option<(Rect, usize)> {
        self.with(|shared| {
            let parent = shared.parent.as_ref().unwrap();
            let host = shared.overlay_host.as_ref()?;
            if host.isHidden() {
                return None;
            }
            let root = host.superlayer()?;
            let rect = from_space(
                host.frame(),
                root.bounds().size.height as f32,
                top_down(&root),
            );
            let overlay = shared.overlay_view.as_ref()?;
            Some((unzoomed(rect, shared.zoom), index_in(parent, overlay)))
        })
        .flatten()
    }
    /// Which native view AppKit's hit testing at window point `(x, y)`
    /// lands in, as a click there would.
    pub fn native_hit(&self, x: f32, y: f32) -> Option<NodeId> {
        self.with(|shared| {
            let parent = shared.parent.as_ref().unwrap();
            // hitTest: takes the point in the receiver's superview's space.
            let point = NSPoint::new((x * shared.zoom) as f64, (y * shared.zoom) as f64);
            // SAFETY: a superview clears its subviews' back pointer as it
            // lets them go, so one still set is alive (main thread).
            let point = match unsafe { parent.superview() } {
                Some(superview) => parent.convertPoint_toView(point, Some(&superview)),
                None => point,
            };
            let hit = parent.hitTest(point)?;
            shared.clips.iter().find_map(|(node, _, content)| {
                content
                    .as_ref()
                    .filter(|content| hit.isDescendantOf(content))
                    .map(|_| *node)
            })
        })
        .flatten()
    }
    /// Route a mouse move to window point `(x, y)` (y down) as AppKit's
    /// would be, through the same monitor, without sending any event: an
    /// `NSEvent` made for the window and handed to the monitor's handler.
    /// The monitor follows moves zgx's view does not hear (a native view
    /// has keyboard focus); the host routes the others the same way.
    pub fn pointer_moved(&self, x: f32, y: f32) {
        let event = self
            .with(|shared| {
                let parent = shared.parent.as_ref()?;
                let window = parent.window()?;
                let height = parent.frame().size.height;
                let (x, y) = ((x * shared.zoom) as f64, (y * shared.zoom) as f64);
                let flipped = NSPoint::new(x, if parent.isFlipped() { y } else { height - y });
                let location = parent.convertPoint_toView(flipped, None);
                objc2_app_kit::NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    objc2_app_kit::NSEventType::MouseMoved,
                    location,
                    objc2_app_kit::NSEventModifierFlags::empty(),
                    0.,
                    window.windowNumber(),
                    None,
                    0,
                    0,
                    0.,
                )
            })
            .flatten();
        if let Some(event) = event {
            pointer_moved(&event, false);
        }
    }
    /// Whether the pointer is over a native view taking input, as the
    /// monitor and the host left it.
    pub fn pointer_over(&self) -> Option<NodeId> {
        self.with(|shared| {
            let parent = shared.parent.as_ref()?;
            router_of(parent)?.pointer.over()
        })
        .flatten()
    }
    /// The window's number (`screencapture -l` takes it).
    pub fn window_number(&self) -> Option<isize> {
        self.with(|shared| {
            shared
                .parent
                .as_ref()?
                .window()
                .map(|window| window.windowNumber())
        })
        .flatten()
    }
    /// Full macOS `NSWindow` (`NSThemeFrame` down through every `CALayer`, `CAMetalLayer`,
    /// `CutView`, `PageView`, `PageHost`, `RenderWidgetHostViewCocoa`, `CALayerHost`,
    /// `OverlayView`, `BackdropView`, titlebar) diagnostic tree with WindowServer-relevant flags.
    pub fn full_window_layer_tree(&self) -> String {
        fn describe(layer: &CALayer, depth: usize, out: &mut String) {
            if depth > 14 {
                return;
            }
            let frame = layer.frame();
            let class = layer.class().name().to_string_lossy().into_owned();
            let hidden = layer.isHidden();
            let opaque = layer.isOpaque();
            let opacity = layer.opacity();
            let mtb = layer.masksToBounds();
            let cr = layer.cornerRadius();
            let mc: usize = unsafe { msg_send![layer, maskedCorners] };
            let aa = layer.allowsEdgeAntialiasing();
            let shadow = layer.shadowOpacity();
            let mask = layer
                .mask()
                .map(|m| {
                    let f = m.frame();
                    format!(
                        " mask={}({:.1},{:.1} {:.1}x{:.1} r{:.1})",
                        m.class().name().to_string_lossy(),
                        f.origin.x,
                        f.origin.y,
                        f.size.width,
                        f.size.height,
                        m.cornerRadius()
                    )
                })
                .unwrap_or_default();
            let filters = unsafe {
                let arr: *mut AnyObject = msg_send![layer, filters];
                arr.as_ref()
                    .map(|arr| {
                        let n: usize = msg_send![arr, count];
                        if n == 0 {
                            String::new()
                        } else {
                            format!(" filters={n}")
                        }
                    })
                    .unwrap_or_default()
            };
            let contents = unsafe {
                let obj: *mut AnyObject = msg_send![layer, contents];
                obj.as_ref()
                    .map(|obj| {
                        let cname: Retained<NSString> = msg_send![obj, className];
                        format!(" contents={cname}")
                    })
                    .unwrap_or_default()
            };
            let ctx = if class == "CALayerHost" {
                let id: u32 = unsafe { msg_send![layer, contextId] };
                format!(" ctx={id}")
            } else {
                String::new()
            };
            let delegate = unsafe {
                let del: *mut AnyObject = msg_send![layer, delegate];
                del.as_ref()
                    .map(|del| {
                        let dname: Retained<NSString> = msg_send![del, className];
                        format!(" view={dname}")
                    })
                    .unwrap_or_default()
            };
            out.push_str(&format!(
                "{}{}{} ({:.0},{:.0} {:.0}x{:.0}) hid={} opq={} a={:.2} mtb={} r={:.1} mc=0x{:x} aa={} sh={:.2}{}{}{}{}\n",
                "  ".repeat(depth),
                class,
                delegate,
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
                usize::from(hidden),
                usize::from(opaque),
                opacity,
                usize::from(mtb),
                cr,
                mc,
                usize::from(aa),
                shadow,
                mask,
                filters,
                contents,
                ctx,
            ));
            if let Some(sublayers) = unsafe { layer.sublayers() } {
                for sublayer in sublayers.iter().take(32) {
                    describe(&sublayer, depth + 1, out);
                }
            }
        }
        self.with(|shared| {
            let mut out = String::new();
            let Some(parent) = shared.parent.as_ref() else {
                return out;
            };
            if let Some(window) = parent.window() {
                let radius: f64 = if window.class().responds_to(sel!(_cornerRadius)) {
                    unsafe { msg_send![&*window, _cornerRadius] }
                } else {
                    -1.
                };
                out.push_str(&format!(
                    "WINDOW opaque={} shadow={} alpha={:.2} scale={:.1} corner={:.1} frame=({:.0},{:.0} {:.0}x{:.0})\n",
                    window.isOpaque(),
                    window.hasShadow(),
                    window.alphaValue(),
                    window.backingScaleFactor(),
                    radius,
                    window.frame().origin.x,
                    window.frame().origin.y,
                    window.frame().size.width,
                    window.frame().size.height,
                ));
            }
            let root_view = unsafe { parent.superview() }.unwrap_or_else(|| parent.clone());
            if let Some(layer) = root_view.layer() {
                describe(&layer, 0, &mut out);
            } else if let Some(layer) = parent.layer() {
                describe(&layer, 0, &mut out);
            }
            out
        })
        .unwrap_or_default()
    }
    /// The content view's layer tree, described (for debugging).
    pub fn layer_tree(&self) -> String {
        fn describe(layer: &CALayer, depth: usize, out: &mut String) {
            if depth > 9 {
                return;
            }
            let frame = layer.frame();
            let mask = layer
                .mask()
                .map(|mask| {
                    let f = mask.frame();
                    format!(
                        " mask=({:.1},{:.1} {:.1}x{:.1} r{:.1})",
                        f.origin.x,
                        f.origin.y,
                        f.size.width,
                        f.size.height,
                        mask.cornerRadius()
                    )
                })
                .unwrap_or_default();
            out.push_str(&format!(
                "{}{} frame=({:.1},{:.1} {:.1}x{:.1}) hidden={} flipped={}{mask}\n",
                "  ".repeat(depth),
                layer.class().name().to_string_lossy(),
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
                layer.isHidden(),
                layer.isGeometryFlipped(),
            ));
            // SAFETY: the layer's live sublayer list, only read while walked.
            if let Some(sublayers) = unsafe { layer.sublayers() } {
                for sublayer in sublayers.iter().take(24) {
                    describe(&sublayer, depth + 1, out);
                }
            }
        }
        self.with(|shared| {
            let mut out = String::new();
            if let Some(layer) = shared.parent.as_ref().and_then(|parent| parent.layer()) {
                describe(&layer, 0, &mut out);
            }
            out
        })
        .unwrap_or_default()
    }
}

/// Whether this macOS has the system's glass (`NSGlassEffectView`, macOS 26).
pub(crate) fn glass_available() -> bool {
    objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
}

/// A glass pane's `NSGlassEffectView`, made the first time and styled as it
/// now asks. Hidden from assistive technology: its node is what speaks.
fn glass_view(
    pane: &zgx::glass::GlassPane,
    mtm: objc2::MainThreadMarker,
) -> Option<Retained<NSView>> {
    use zgx::glass::{GlassStyle, GlassVariant};
    let style = pane.style();
    let view = match pane.view() {
        Some(view) => view
            .downcast_ref::<(Retained<NSView>, std::cell::Cell<Option<GlassStyle>>)>()?
            .0
            .clone(),
        None => {
            let class = objc2::runtime::AnyClass::get(c"NSGlassEffectView")?;
            let _ = mtm;
            // SAFETY: `new` on an NSView subclass, on the main thread (`mtm`).
            let view: Retained<NSView> = unsafe { msg_send![class, new] };
            objc2_app_kit::NSAccessibility::setAccessibilityElement(&*view, false);
            pane.set_view(Rc::new((
                view.clone(),
                std::cell::Cell::new(None::<GlassStyle>),
            )));
            view
        }
    };
    let held = pane.view()?;
    let (_, shown) =
        held.downcast_ref::<(Retained<NSView>, std::cell::Cell<Option<GlassStyle>>)>()?;
    if shown.get() != Some(style) {
        shown.set(Some(style));
        let variant: isize = match style.variant {
            GlassVariant::Regular => 0,
            GlassVariant::Clear => 1,
        };
        // A capsule's radius: half a box as large as any.
        let radius = if style.radius.is_finite() {
            f64::from(style.radius)
        } else {
            1e4
        };
        // SAFETY: NSGlassEffectView's setters, on the main thread; a tint is
        // a fresh NSColor, kept by the view.
        unsafe {
            let _: () = msg_send![&*view, setStyle: variant];
            let _: () = msg_send![&*view, setCornerRadius: radius];
            let tint: Option<Retained<objc2_app_kit::NSColor>> = style.tint.map(|tint| {
                objc2_app_kit::NSColor::colorWithSRGBRed_green_blue_alpha(
                    f64::from(tint.0) / 255.,
                    f64::from(tint.1) / 255.,
                    f64::from(tint.2) / 255.,
                    f64::from(tint.3) / 255.,
                )
            });
            let _: () = msg_send![&*view, setTintColor: tint.as_deref()];
        }
    }
    Some(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_corner_mask_handles_plain_and_bottom_rounded() {
        assert_eq!(
            uniform_corner_mask([0., 0., 0., 0.], true),
            Some((0., CA_ALL_CORNERS))
        );
        // Bottom-left and bottom-right in top-down space map to MaxY corners (0xc).
        assert_eq!(
            uniform_corner_mask([0., 0., 15., 15.], true),
            Some((15., CA_MIN_X_MAX_Y | CA_MAX_X_MAX_Y))
        );
        // Same corners in bottom-up space map to MinY corners (0x3).
        assert_eq!(
            uniform_corner_mask([0., 0., 15., 15.], false),
            Some((15., CA_MIN_X_MIN_Y | CA_MAX_X_MIN_Y))
        );
        // Split-view single corner.
        assert_eq!(
            uniform_corner_mask([0., 0., 0., 15.], true),
            Some((15., CA_MIN_X_MAX_Y))
        );
        // Two distinct non-zero radii require the two-radius path.
        assert_eq!(uniform_corner_mask([10., 10., 15., 15.], true), None);
    }

    #[test]
    fn two_radius_corner_masks_splits_top_and_bottom_radii() {
        assert_eq!(
            two_radius_corner_masks([10., 10., 15., 15.], true),
            Some((
                (10., CA_MIN_X_MIN_Y | CA_MAX_X_MIN_Y),
                (15., CA_MIN_X_MAX_Y | CA_MAX_X_MAX_Y),
            ))
        );
        assert_eq!(
            two_radius_corner_masks([10., 10., 10., 15.], true),
            Some((
                (10., CA_MIN_X_MIN_Y | CA_MAX_X_MIN_Y | CA_MAX_X_MAX_Y),
                (15., CA_MIN_X_MAX_Y),
            ))
        );
        assert_eq!(two_radius_corner_masks([10., 12., 15., 15.], true), None);
        assert_eq!(two_radius_corner_masks([0., 0., 15., 15.], true), None);
    }
}
