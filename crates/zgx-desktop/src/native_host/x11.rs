//! Native views on Linux under X11: each is a child window of the zgx
//! window (an X11 window id, `NativeContent::Platform` holding a `u64`),
//! placed and clipped with the Shape extension, as `child.rs` does with
//! window regions on Windows. Wayland windows can't hold foreign child
//! windows, so there native views stay unsupported (placeholders).
//!
//! There is no overlay plane yet: zgx paint over a native view draws under
//! it. The boxes of overlay paint that take the pointer, and those with a
//! solid fill (tooltips), are cut out of the views' shapes instead, so menus
//! and popovers show (and take input) there. Corners are cut pixel by pixel,
//! aliased, as Windows' regions are.
use x11rb::{
    connection::{Connection, RequestConnection as _},
    protocol::{
        shape::{self, ConnectionExt as _},
        xproto::{ConfigureWindowAux, ConnectionExt as _, InputFocus, MapState, Rectangle, StackMode, Window},
    },
    rust_connection::RustConnection,
};
use zgx::{
    input::InputDispatcher,
    native_view::{NativeContent, NativePlacement, NativeViews, PlaneSplit},
    scene::{NodeId, NodeKind, Rect, RoundRect, Scene},
    widgets::Ui,
};

/// The macOS host's frame transaction has no counterpart here.
pub(crate) struct Transaction;

/// An overlay box cut out of native views: its rounded box, its ancestors' clip (window points) and the native views
/// inside it, which it doesn't cut.
type Hole = (RoundRect, Option<Rect>, Vec<NodeId>);

struct Clip {
    window: Window,
    /// Its placement, the cut-outs and the scale it was placed with.
    placed: Option<(NativePlacement, Vec<Hole>, f32)>,
    shown: bool,
}

pub(crate) struct Surfaces {
    connection: RustConnection,
    root: Window,
    parent: Window,
    /// Device pixels per point of the window (its scale factor).
    window_scale: f32,
    clips: Vec<(NodeId, Clip)>,
    holes: Vec<Hole>,
    focus: Option<NodeId>,
    /// The window in a native view that had the keyboard last.
    inner: Option<Window>,
    /// Another window has the keyboard.
    away: bool,
    zgx_focus: Option<NodeId>,
    zoom: f32,
    shape: bool,
}

/// Device pixels of `rect` (window points) relative to `origin` (pixels).
fn pixels(rect: Rect, scale: f32, origin: (i32, i32)) -> (i32, i32, i32, i32) {
    let p = |v: f32| (v * scale).round() as i32;
    (
        p(rect.x) - origin.0,
        p(rect.y) - origin.1,
        p(rect.x + rect.width) - origin.0,
        p(rect.y + rect.height) - origin.1,
    )
}

/// Device pixels wholly inside `rect` relative to `origin`: a native view's
/// visible part (see `child.rs`).
fn inner_pixels(rect: Rect, scale: f32, origin: (i32, i32)) -> Box4 {
    let (ceil, floor) = (
        |v: f32| (v * scale - 0.01).ceil() as i32,
        |v: f32| (v * scale + 0.01).floor() as i32,
    );
    (
        ceil(rect.x) - origin.0,
        ceil(rect.y) - origin.1,
        floor(rect.x + rect.width) - origin.0,
        floor(rect.y + rect.height) - origin.1,
    )
}

/// `(left, top, right, bottom)`, in pixels.
type Box4 = (i32, i32, i32, i32);

fn intersect(a: Box4, b: Box4) -> Option<Box4> {
    let (l, t, r, b) = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3));
    (l < r && t < b).then_some((l, t, r, b))
}

/// The strips outside a rounded box's corners, one row of pixels each.
fn corners(round: &RoundRect, scale: f32, origin: (i32, i32)) -> Vec<Box4> {
    let (left, top, right, bottom) = pixels(round.rect, scale, origin);
    let side = (right - left).min(bottom - top).max(0);
    let mut strips = Vec::new();
    // Top-left, top-right, bottom-right, bottom-left.
    for (corner, radius) in round.radii.iter().enumerate() {
        let radius = (radius * scale).max(0.).min(side as f32 * 0.5);
        for row in 0..radius.ceil() as i32 {
            let dy = radius - row as f32 - 0.5;
            let inside = (radius * radius - dy * dy).max(0.).sqrt();
            let span = (radius - inside).floor() as i32;
            if span <= 0 {
                continue;
            }
            let y = if corner < 2 { top + row } else { bottom - 1 - row };
            let x = if corner == 0 || corner == 3 { left } else { right - span };
            strips.push((x, y, x + span, y + 1));
        }
    }
    strips
}

/// A rounded box as boxes that don't overlap.
fn round_boxes(round: &RoundRect, scale: f32, origin: (i32, i32)) -> Vec<Box4> {
    let mut boxes = vec![pixels(round.rect, scale, origin)];
    for strip in corners(round, scale, origin) {
        boxes = boxes.into_iter().flat_map(|from| subtract(from, strip)).collect();
    }
    boxes
}

/// `(left, top, right, bottom)` boxes covering `from` less `cut`.
fn subtract(from: Box4, cut: Box4) -> Vec<Box4> {
    let (l, t, r, b) = from;
    let (cl, ct, cr, cb) = (cut.0.max(l), cut.1.max(t), cut.2.min(r), cut.3.min(b));
    if cl >= cr || ct >= cb {
        return vec![from];
    }
    [(l, t, r, ct), (l, cb, r, b), (l, ct, cl, cb), (cr, ct, r, cb)]
        .into_iter()
        .filter(|(l, t, r, b)| l < r && t < b)
        .collect()
}

fn rectangle((l, t, r, b): (i32, i32, i32, i32)) -> Rectangle {
    Rectangle {
        x: l as i16,
        y: t as i16,
        width: (r - l) as u16,
        height: (b - t) as u16,
    }
}

/// Whether `node` fills its box with a colour that hides what is under it.
fn solid(scene: &Scene, node: NodeId) -> bool {
    match scene.kind(node) {
        NodeKind::Panel { quad, .. } | NodeKind::Quad(quad) => quad.fill.3 >= 230,
        NodeKind::Rect(color) => color.3 >= 230,
        _ => false,
    }
}

impl Surfaces {
    pub fn new(window: &winit::window::Window) -> Result<Self, String> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = window.window_handle().map_err(|error| error.to_string())?;
        let parent = match handle.as_raw() {
            RawWindowHandle::Xlib(handle) => handle.window as Window,
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            other => {
                return Err(format!(
                    "native views need an X11 window (XWayland under Wayland), not {other:?}"
                ));
            }
        };
        let (connection, screen) = x11rb::connect(None).map_err(|error| error.to_string())?;
        let root = connection.setup().roots[screen].root;
        let shape = connection
            .extension_information(shape::X11_EXTENSION_NAME)
            .ok()
            .flatten()
            .is_some();
        Ok(Self {
            connection,
            root,
            parent,
            window_scale: window.scale_factor() as f32,
            clips: Vec::new(),
            holes: Vec::new(),
            focus: None,
            inner: None,
            away: false,
            zgx_focus: None,
            zoom: 1.,
            shape,
        })
    }
    /// Device pixels per zgx point.
    fn scale(&self) -> f32 {
        self.zoom * self.window_scale
    }
    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom;
    }
    /// Follow the window's scale factor (it moved to another monitor).
    pub fn set_window_scale(&mut self, scale: f32) -> bool {
        let changed = self.window_scale != scale;
        self.window_scale = scale;
        changed
    }
    pub fn differs(&self, split: &PlaneSplit, previous: &PlaneSplit) -> bool {
        split.natives() != previous.natives()
    }
    /// Note the overlay boxes that take the pointer or are solid: cut out of
    /// native views at the next `apply`. Returns whether they changed. A
    /// translucent box the pointer passes through (a veil over a page) is
    /// left under the view: cut out, it would take the page with it.
    pub fn cut_outs(&mut self, scene: &Scene, input: &InputDispatcher, split: &PlaneSplit) -> bool {
        let holes: Vec<Hole> = split
            .overlay_boxes()
            .iter()
            .filter(|(node, ..)| {
                let takes = input.try_receives_pointer(scene, *node) == Some(true)
                    && split.passes_pointer(scene, input, *node) == Some(false);
                takes || solid(scene, *node)
            })
            .map(|(node, round, clip)| {
                let inside = split
                    .natives()
                    .iter()
                    .filter(|placement| scene.ancestors(placement.node).any(|a| a == *node))
                    .map(|placement| placement.node)
                    .collect();
                (*round, *clip, inside)
            })
            .collect();
        let changed = holes != self.holes;
        self.holes = holes;
        changed
    }
    fn hide(&self, clip: &Clip) {
        let _ = self.connection.unmap_window(clip.window);
    }
    /// Move native views to `split`'s placements.
    pub fn apply(&mut self, natives: &NativeViews, split: &PlaneSplit) {
        let scale = self.scale();
        let views = natives.views();
        let gone: Vec<Window> = self
            .clips
            .iter()
            .filter(|(node, clip)| clip.shown && !views.iter().any(|(other, _)| other == node))
            .map(|(_, clip)| clip.window)
            .collect();
        for window in gone {
            let _ = self.connection.unmap_window(window);
        }
        self.clips.retain(|(node, _)| views.iter().any(|(other, _)| other == node));
        let mut reorder = false;
        for (node, content) in &views {
            let NativeContent::Platform(view) = content else {
                continue;
            };
            let Some(&window) = view.downcast_ref::<u64>() else {
                continue;
            };
            let window = window as Window;
            if window == 0 {
                continue;
            }
            let index = match self.clips.iter().position(|(other, _)| other == node) {
                Some(index) if self.clips[index].1.window == window => index,
                Some(index) => {
                    self.clips[index].1 = Clip { window, placed: None, shown: false };
                    index
                }
                None => {
                    self.clips.push((*node, Clip { window, placed: None, shown: false }));
                    self.clips.len() - 1
                }
            };
            let parent = self
                .connection
                .query_tree(window)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|tree| tree.parent);
            if parent != Some(self.parent) {
                // Mounted: a child of this window from now on.
                let _ = self.connection.reparent_window(window, self.parent, 0, 0);
                self.clips[index].1.placed = None;
                self.clips[index].1.shown = false;
                reorder = true;
            }
            let was = self.clips[index].1.placed.as_ref().map(|(p, _, _)| p.order);
            let placement = split.native(*node).cloned();
            let holes = self.holes.clone();
            let mut clip = std::mem::replace(&mut self.clips[index].1, Clip { window, placed: None, shown: false });
            self.place(&mut clip, placement, &holes, scale);
            if clip.placed.as_ref().map(|(p, _, _)| p.order) != was {
                reorder = true;
            }
            self.clips[index].1 = clip;
        }
        if reorder {
            // Paint order: each later view above the ones before.
            let mut ordered: Vec<(usize, Window)> = self
                .clips
                .iter()
                .filter_map(|(_, clip)| clip.placed.as_ref().map(|(p, _, _)| (p.order, clip.window)))
                .collect();
            ordered.sort_by_key(|(order, _)| *order);
            for (_, window) in ordered {
                let _ = self
                    .connection
                    .configure_window(window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
            }
        }
        let _ = self.connection.flush();
    }
    fn place(&self, clip: &mut Clip, placement: Option<NativePlacement>, holes: &[Hole], scale: f32) {
        let visible = placement
            .as_ref()
            .filter(|placement| placement.opacity > 0.01)
            .and_then(|placement| placement.visible());
        let (Some(placement), Some(visible)) = (placement, visible) else {
            if clip.shown {
                self.hide(clip);
                clip.shown = false;
            }
            clip.placed = None;
            return;
        };
        let holes: Vec<Hole> = holes
            .iter()
            .filter(|(round, within, inside)| {
                let reach = within.map_or(Some(round.rect), |within| round.rect.intersection(within));
                !inside.contains(&placement.node) && reach.is_some_and(|reach| reach.intersects(visible))
            })
            .cloned()
            .collect();
        let moved = !clip.shown
            || clip
                .placed
                .as_ref()
                .is_none_or(|(old, _, old_scale)| *old != placement || *old_scale != scale);
        if !moved && clip.placed.as_ref().is_some_and(|(_, old, _)| *old == holes) {
            return;
        }
        let (left, top, right, bottom) = pixels(placement.frame, scale, (0, 0));
        let origin = (left, top);
        if self.shape {
            // The visible part, rounded by each rounded clip, less cut-outs, in the view's own pixels.
            let mut boxes = vec![inner_pixels(visible, scale, origin)];
            for round in &placement.rounded {
                let within = pixels(round.rect, scale, origin);
                boxes = boxes.into_iter().filter_map(|from| intersect(from, within)).collect();
                for strip in corners(round, scale, origin) {
                    boxes = boxes.into_iter().flat_map(|from| subtract(from, strip)).collect();
                }
            }
            for (round, within, _) in &holes {
                let within = within.map(|within| pixels(within, scale, origin));
                for cut in round_boxes(round, scale, origin) {
                    let cut = match within {
                        Some(within) => intersect(cut, within),
                        None => Some(cut),
                    };
                    if let Some(cut) = cut {
                        boxes = boxes.into_iter().flat_map(|from| subtract(from, cut)).collect();
                    }
                }
            }
            let rectangles: Vec<Rectangle> = boxes.into_iter().map(rectangle).collect();
            let _ = self.connection.shape_rectangles(
                shape::SO::SET,
                shape::SK::BOUNDING,
                x11rb::protocol::xproto::ClipOrdering::UNSORTED,
                clip.window,
                0,
                0,
                &rectangles,
            );
        }
        if moved {
            let aux = ConfigureWindowAux::new()
                .x(left)
                .y(top)
                .width((right - left).max(1) as u32)
                .height((bottom - top).max(1) as u32);
            let _ = self.connection.configure_window(clip.window, &aux);
            let _ = self.connection.map_window(clip.window);
        }
        clip.shown = true;
        clip.placed = Some((placement, holes, scale));
    }
    /// Whether `inner` is `outer` or inside it.
    fn within(&self, inner: Window, outer: Window) -> bool {
        let mut current = inner;
        for _ in 0..64 {
            if current == outer {
                return true;
            }
            let Some(tree) = self.connection.query_tree(current).ok().and_then(|c| c.reply().ok()) else {
                return false;
            };
            if tree.parent == self.root || tree.parent == x11rb::NONE {
                return false;
            }
            current = tree.parent;
        }
        false
    }
    fn input_focus(&self) -> Option<Window> {
        let focus = self.connection.get_input_focus().ok()?.reply().ok()?.focus;
        (focus > 1).then_some(focus)
    }
    /// The native view whose window (or a window inside it) has keyboard focus, and that window.
    fn focused_window(&self) -> Option<(NodeId, Window)> {
        let focus = self.input_focus()?;
        self.clips
            .iter()
            .find_map(|(node, clip)| self.within(focus, clip.window).then_some((*node, focus)))
    }
    fn focused_view(&self) -> Option<NodeId> {
        self.focused_window().map(|(node, _)| node)
    }
    /// Whether the keyboard is with this window or a native view in it.
    pub fn has_keyboard(&self) -> bool {
        self.input_focus().is_some_and(|focus| self.within(focus, self.parent))
    }
    /// The window that takes the keyboard for the native view in `view`: the one inside it that
    /// had it last, or the one in front, while in sight.
    fn keyboard_window(&self, view: Window) -> Window {
        let in_sight = |window: &Window| {
            let state = self.connection.get_window_attributes(*window).ok();
            state
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|reply| reply.map_state == MapState::VIEWABLE)
        };
        let last = self.inner.filter(|inner| self.within(*inner, view)).filter(in_sight);
        last.or_else(|| {
            let tree = self.connection.query_tree(view).ok()?.reply().ok()?;
            tree.children.into_iter().rev().find(|child| in_sight(child))
        })
        .unwrap_or(view)
    }
    fn focus_window(&self, window: Window) {
        let _ = self
            .connection
            .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME);
        let _ = self.connection.flush();
    }
    /// A press zgx takes: keyboard focus leaves a native view for the window.
    pub fn pointer_down(&mut self) {
        if self.focused_view().is_some() {
            self.focus_window(self.parent);
        }
    }
    /// Agree zgx's focus with the window that has X11's keyboard focus.
    pub fn sync_focus(&mut self, ui: &Ui, natives: &NativeViews) {
        self.follow_zgx_focus(ui, natives);
        // Another window has the keyboard: zgx's focus stays where it was. Back with this one,
        // which is given it whole, it returns to the native view that had it.
        if !self.has_keyboard() {
            self.away = true;
            return;
        }
        let focused = self.focused_window();
        if std::mem::take(&mut self.away)
            && focused.is_none()
            && let Some(node) = self.focus
            && let Some((_, clip)) = self.clips.iter().find(|(other, clip)| *other == node && clip.shown)
        {
            self.focus_window(self.keyboard_window(clip.window));
            return;
        }
        if let Some((_, window)) = focused {
            self.inner = Some(window);
        }
        let focused = focused.map(|(node, _)| node);
        if focused == self.focus {
            return;
        }
        let previous = std::mem::replace(&mut self.focus, focused);
        match focused {
            Some(node) if ui.input.focused() != Some(node) && natives.contains(node) => {
                ui.input.focus(&ui.scene, Some(node));
            }
            None if previous.is_some() && ui.input.focused() == previous => {
                ui.input.focus(&ui.scene, None);
            }
            _ => {}
        }
        self.zgx_focus = ui.input.focused();
    }
    fn follow_zgx_focus(&mut self, ui: &Ui, natives: &NativeViews) {
        let now = ui.input.focused();
        if now == self.zgx_focus {
            return;
        }
        self.zgx_focus = now;
        let window = now.filter(|node| natives.contains(*node)).and_then(|node| {
            self.clips
                .iter()
                .find(|(other, clip)| *other == node && clip.shown)
                .map(|(_, clip)| clip.window)
        });
        if let Some(window) = window {
            if !self.input_focus().is_some_and(|focus| self.within(focus, window)) {
                self.focus_window(self.keyboard_window(window));
            }
        } else if self.focus.is_some() && self.focused_view() == self.focus {
            // Only from the view that held it at the last check, as on macOS: one
            // that took it since (the app handing a page the keyboard as a field
            // lets go, as Escape in an address bar does) keeps it.
            self.focus_window(self.parent);
        }
    }
}
