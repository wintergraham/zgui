//! A view a pinch magnifies as a browser's does a page (`View::pinch_zoom`):
//! about the fingers, 1 to 5 times, without laying anything out again
//! (`View::zoomable` does that). It shows through a scale about a point of
//! its own box, so its edges never come inside the box, and what holds it
//! clips the rest. While magnified, a scroll over it moves the view first
//! and goes on to what is under the pointer once the view is at its edge.
//!
//! It works on the document's events, not as a listener of the node's: a
//! wheel gesture latched to a scroll view goes to that view alone
//! (`InputDispatcher`), and elastic scrolling and the swipe between pages
//! read what is left of a scroll before any node hears it.
use crate::{
    input::InputEvent,
    scene::{LocalTransform, NodeId, Rect, Scene},
    time::Instant,
    widgets::Ui,
};
use std::{cell::Cell, rc::Rc, time::Duration};

/// The most a pinch magnifies.
const MOST: f32 = 5.;
/// Under this it shows at 1: what a pinch out leaves a hair short of it.
const LEAST: f32 = 1.005;
/// How long a double tap's zoom takes.
const GLIDE: Duration = Duration::from_millis(220);

/// How magnified a view is and where: `origin` is the point of its box, in
/// fractions of its size, that shows where it is laid out. Within 0 and 1 the
/// view covers its box, so a pan is held there, whatever size it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    zoom: f32,
    origin: (f32, f32),
}
impl Place {
    const REST: Self = Self {
        zoom: 1.,
        origin: (0.5, 0.5),
    };
    /// Magnified enough to show.
    fn zoomed(self) -> bool {
        self.zoom >= LEAST
    }
    /// How magnified it shows.
    fn shown(self) -> f32 {
        match self.zoomed() {
            true => self.zoom,
            false => 1.,
        }
    }
    /// How far a view of `size` is panned: the points of it past its box's
    /// left and top edges.
    fn offset(self, size: (f32, f32)) -> (f32, f32) {
        let room = self.zoom - 1.;
        (self.origin.0 * room * size.0, self.origin.1 * room * size.1)
    }
    /// `zoom` times, panned by `offset`, as far as the view reaches.
    fn new(zoom: f32, offset: (f32, f32), size: (f32, f32)) -> Self {
        let zoom = match zoom.is_finite() {
            true => zoom.clamp(1., MOST),
            false => 1.,
        };
        let origin = |offset: f32, size: f32| {
            let room = (zoom - 1.) * size;
            match room > 0. && offset.is_finite() {
                true => (offset / room).clamp(0., 1.),
                false => 0.5,
            }
        };
        Self {
            zoom,
            origin: (origin(offset.0, size.0), origin(offset.1, size.1)),
        }
    }
    /// Magnified to `zoom` with what shows at `at` (from the box's corner)
    /// staying there, as far as the view reaches.
    fn about(self, zoom: f32, at: (f32, f32), size: (f32, f32)) -> Self {
        let zoom = match zoom.is_finite() {
            true => zoom.clamp(1., MOST),
            false => self.zoom,
        };
        let (offset, by) = (self.offset(size), zoom / self.zoom);
        Self::new(
            zoom,
            ((at.0 + offset.0) * by - at.0, (at.1 + offset.1) * by - at.1),
            size,
        )
    }
    /// Panned by `by` as far as the view reaches, and how much of it that
    /// was.
    fn panned(self, by: (f32, f32), size: (f32, f32)) -> (Self, (f32, f32)) {
        let was = self.offset(size);
        let next = Self::new(self.zoom, (was.0 + by.0, was.1 + by.1), size);
        let now = next.offset(size);
        (next, (now.0 - was.0, now.1 - was.1))
    }
    /// Part of the way (`t`) from this to `to`: what shows moves in a line.
    fn toward(self, to: Self, t: f32, size: (f32, f32)) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let (from, end) = (self.offset(size), to.offset(size));
        Self::new(
            mix(self.zoom, to.zoom),
            (mix(from.0, end.0), mix(from.1, end.1)),
            size,
        )
    }
    fn transform(self) -> LocalTransform {
        match self.zoomed() {
            true => LocalTransform {
                scale: (self.zoom, self.zoom),
                origin: self.origin,
                ..LocalTransform::IDENTITY
            },
            false => LocalTransform::IDENTITY,
        }
    }
}

/// A double tap's zoom under way.
#[derive(Clone, Copy)]
struct Glide {
    from: Place,
    to: Place,
    start: Instant,
    next: Instant,
}

/// A node a pinch magnifies.
pub(crate) struct PinchView {
    node: NodeId,
    place: Rc<Cell<Place>>,
    glide: Cell<Option<Glide>>,
    /// Told how magnified it is as the user changes it.
    set: Box<dyn Fn(f32)>,
}
impl PinchView {
    /// Show it at `place`.
    fn show(&self, ui: &Ui, place: Place) {
        let was = self.place.replace(place);
        if was == place {
            return;
        }
        {
            let mut scene = ui.scene.borrow_mut();
            if !scene.contains(self.node) {
                return;
            }
            scene.set_draws_in_view(self.node, place.zoomed());
            scene.set_local_transform(self.node, place.transform());
        }
        if was.shown() != place.shown() {
            (self.set)(place.shown());
        }
    }
}

/// `node`'s box as laid out, and window point (`x`, `y`) from its corner in
/// the points it is laid out in (its parent's).
fn placed(scene: &Scene, node: NodeId, x: f32, y: f32) -> Option<(Rect, (f32, f32))> {
    let bounds = scene.bounds(node);
    let (x, y) = match scene.parent(node) {
        Some(parent) => scene.point_in(parent, x, y)?,
        None => (x, y),
    };
    (bounds.width > 0. && bounds.height > 0.).then_some((bounds, (x - bounds.x, y - bounds.y)))
}

/// The innermost view a pinch at (`x`, `y`) magnifies, and what is under it,
/// as the pointer finds it: an app's empty overlays over the page (its
/// menus' layer) are in the way of neither.
fn under(ui: &Ui, x: f32, y: f32) -> Option<(Rc<PinchView>, NodeId)> {
    let views = ui.storage.pinch_views.borrow();
    if views.is_empty() {
        return None;
    }
    let scene = ui.scene.borrow();
    let view = |node: NodeId| views.iter().find(|view| view.node == node);
    let (node, hit) = (ui.input).pointer_within(&scene, x, y, |node| view(node).is_some())?;
    Some((view(node)?.clone(), hit))
}

/// Before a scroll goes anywhere: a magnified view under it pans, and only
/// what is left past its edge goes on (`None`: it took it all). And whether
/// it took any.
pub(crate) fn before_scroll(ui: &Ui, event: InputEvent) -> (Option<InputEvent>, bool) {
    let InputEvent::Scroll {
        x,
        y,
        delta_x,
        delta_y,
    } = event
    else {
        return (Some(event), false);
    };
    let magnified = |view: &Rc<PinchView>| view.place.get().zoomed();
    if !ui.storage.pinch_views.borrow().iter().any(magnified)
        || crate::zoom::wheel_zooms()
        || crate::elastic::holds_scroll(ui)
    {
        return (Some(event), false);
    }
    let Some((view, _)) = under(ui, x, y).filter(|(view, _)| magnified(view)) else {
        return (Some(event), false);
    };
    let Some((next, left)) = ({
        let scene = ui.scene.borrow();
        placed(&scene, view.node, x, y).map(|(bounds, _)| {
            let parent = scene.parent(view.node).unwrap_or(view.node);
            let by = scene.local_delta(parent, (x, y), (delta_x, delta_y));
            let (next, took) = view.place.get().panned(by, (bounds.width, bounds.height));
            // Back in the window's points.
            let left = |delta: f32, by: f32, took: f32| match (by - took).abs() < 0.01 {
                true => 0.,
                false => delta * (by - took) / by,
            };
            (
                next,
                (left(delta_x, by.0, took.0), left(delta_y, by.1, took.1)),
            )
        })
    }) else {
        return (Some(event), false);
    };
    let took = next != view.place.get();
    if took {
        view.glide.set(None);
        view.show(ui, next);
        crate::elastic::scroll_taken(ui);
    }
    // Its main way alone goes on: what drifts off a pan down the view is no
    // scroll across what is in it, nor a swipe between pages.
    let (delta_x, delta_y) = match delta_x.abs() > delta_y.abs() {
        true => (left.0, 0.),
        false => (0., left.1),
    };
    let rest = (delta_x != 0. || delta_y != 0.).then_some(InputEvent::Scroll {
        x,
        y,
        delta_x,
        delta_y,
    });
    (rest, took)
}

/// A pinch no node took: the view under it magnifies about it. Whether one
/// is there (at its limit too: nothing else zooms in its place).
pub(crate) fn pinched(ui: &Ui, x: f32, y: f32, delta: f32) -> bool {
    let Some((view, _)) = under(ui, x, y).filter(|_| delta.is_finite()) else {
        return false;
    };
    let at = placed(&ui.scene.borrow(), view.node, x, y);
    if let Some((bounds, at)) = at {
        view.glide.set(None);
        let place = view.place.get();
        view.show(
            ui,
            place.about(place.zoom * (1. + delta), at, (bounds.width, bounds.height)),
        );
    }
    true
}

/// How much a double tap on `hit` magnifies `view`, and the middle of what
/// it shows across, from its corner: the innermost box round the tap wide
/// enough to be a column of the page, filling the view. Twice, about the
/// tap, where there is none.
fn target(scene: &Scene, view: NodeId, hit: NodeId, bounds: Rect) -> (f32, Option<f32>) {
    std::iter::once(hit)
        .chain(scene.ancestors(hit))
        .take_while(|node| *node != view)
        .map(|node| scene.bounds(node))
        .find(|b| b.width >= bounds.width * 0.3)
        .filter(|b| b.width <= bounds.width * 0.8)
        .map_or((2., None), |b| {
            (
                (bounds.width * 0.95 / b.width).min(3.),
                Some(b.x + b.width / 2. - bounds.x),
            )
        })
}

impl Ui {
    /// A double tap of two fingers at (`x`, `y`) (macOS's smart magnify): the
    /// view there that a pinch magnifies (`View::pinch_zoom`) glides to what
    /// is under them, or back out. Whether one is there.
    #[doc(hidden)]
    pub fn smart_magnify(&self, x: f32, y: f32) -> bool {
        let Some((view, hit)) = under(self, x, y) else {
            return false;
        };
        let from = view.place.get();
        let to = {
            let scene = self.scene.borrow();
            let Some((bounds, at)) = placed(&scene, view.node, x, y) else {
                return true;
            };
            match from.zoomed() {
                true => Place::REST,
                false => {
                    let (zoom, middle) = target(&scene, view.node, hit, bounds);
                    let across = match middle {
                        Some(middle) => middle * zoom - bounds.width / 2.,
                        None => at.0 * (zoom - 1.),
                    };
                    Place::new(
                        zoom,
                        (across, at.1 * (zoom - 1.)),
                        (bounds.width, bounds.height),
                    )
                }
            }
        };
        let now = crate::clock::now();
        view.glide.set(Some(Glide {
            from,
            to,
            start: now,
            next: now,
        }));
        true
    }
}

/// When a double tap's zoom next moves.
pub(crate) fn next_step(ui: &Ui) -> Option<Instant> {
    let views = ui.storage.pinch_views.borrow();
    views
        .iter()
        .filter_map(|view| view.glide.get().map(|glide| glide.next))
        .min()
}

/// Move a double tap's zoom on, if it is due. Whether it moved.
pub(crate) fn advance(ui: &Ui, now: Instant) -> bool {
    let due: Vec<_> = (ui.storage.pinch_views.borrow().iter())
        .filter_map(|view| Some((view.clone(), view.glide.get()?)))
        .filter(|(_, glide)| glide.next <= now)
        .collect();
    let moved = !due.is_empty();
    for (view, glide) in due {
        let bounds = {
            let scene = ui.scene.borrow();
            scene.contains(view.node).then(|| scene.bounds(view.node))
        };
        let Some(bounds) = bounds else {
            view.glide.set(None);
            continue;
        };
        let t = now.saturating_duration_since(glide.start).as_secs_f32() / GLIDE.as_secs_f32();
        if t >= 1. {
            view.glide.set(None);
            view.show(ui, glide.to);
            continue;
        }
        view.glide.set(Some(Glide {
            next: now + ui.refresh_interval(),
            ..glide
        }));
        // Out and in, eased both ends (smoothstep).
        let t = t * t * (3. - 2. * t);
        view.show(
            ui,
            glide
                .from
                .toward(glide.to, t, (bounds.width, bounds.height)),
        );
    }
    moved
}

impl crate::compose::View {
    /// Let a trackpad's pinch magnify it as a browser's does a page: about
    /// the fingers, 1 to 5 times, `zoom` saying how much (setting it to 1
    /// puts it back). Nothing is laid out again, as `zoomable` does; it
    /// shows scaled, drawn at its scale once it rests, and only as much of
    /// it as shows. What holds it clips it (`overflow_hidden`).
    ///
    /// While magnified a scroll over it moves the view first, then what is
    /// under the pointer once the view is at its edge. A node in it that
    /// takes the pinch itself (`on_event`, `zoomable`) keeps it. At 1 it is
    /// a view like any other: no layer, no frames.
    pub fn pinch_zoom(self, zoom: crate::reactive::Signal<f32>) -> Self {
        let written = zoom.clone();
        self.pinch_zoom_with(
            Box::new(move || zoom.get()),
            Box::new(move |zoom| {
                written.set(zoom);
            }),
        )
    }
    /// `pinch_zoom`, its state read (tracked) and written through the
    /// caller's own: a script's number state.
    #[doc(hidden)]
    #[inline(never)]
    pub fn pinch_zoom_with(self, mut get: Box<dyn FnMut() -> f32>, set: Box<dyn Fn(f32)>) -> Self {
        use crate::style::{Styled, Styles};
        let place = Rc::new(Cell::new(Place::REST));
        let styled = place.clone();
        // Its style applied again (a theme's change) shows it where it is.
        self.more_style(move |_, out| {
            let place = styled.get();
            if place.zoomed() {
                let styles = out.take().unwrap_or_else(Styles::new);
                *out = Some(
                    styles
                        .scale(place.zoom)
                        .transform_origin(place.origin.0, place.origin.1),
                );
            }
        })
        .on_mount(move |handle| {
            let Some(mut ui) = handle.ui_handle().upgrade() else {
                return;
            };
            let node = handle.node();
            let view = Rc::new(PinchView {
                node,
                place,
                glide: Cell::new(None),
                set,
            });
            {
                let scene = ui.scene.borrow();
                let mut views = ui.storage.pinch_views.borrow_mut();
                views.retain(|view| scene.contains(view.node));
                views.push(view.clone());
            }
            let weak = ui.downgrade();
            ui.bind(node, move || {
                let zoom = get();
                let was = view.place.get();
                if zoom == was.shown() {
                    return;
                }
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                // The app's own: about the middle of what shows.
                let bounds = ui.scene.borrow().bounds(node);
                let size = (bounds.width, bounds.height);
                view.glide.set(None);
                view.show(&ui, was.about(zoom, (size.0 / 2., size.1 / 2.), size));
            });
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SIZE: (f32, f32) = (800., 600.);

    /// What `place` shows at `at`: the point of the content there.
    fn content(place: Place, at: (f32, f32)) -> (f32, f32) {
        let inverse = place
            .transform()
            .matrix(Rect::new(0., 0., SIZE.0, SIZE.1))
            .inverse()
            .unwrap();
        inverse.point(at.0, at.1)
    }

    #[test]
    fn a_pinch_keeps_what_is_under_the_fingers_and_a_pan_stops_at_the_edges() {
        let near = |a: (f32, f32), b: (f32, f32)| {
            assert!(
                (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01,
                "{a:?} {b:?}"
            );
        };
        // About the fingers, wherever they are, from wherever it is.
        let fingers = (200., 450.);
        let zoomed = Place::REST.about(2., fingers, SIZE);
        near(content(zoomed, fingers), fingers);
        let elsewhere = (500., 100.);
        let more = zoomed.about(3.5, elsewhere, SIZE);
        near(content(more, elsewhere), content(zoomed, elsewhere));
        // A scroll moves the content by as much, and hits follow it.
        let (panned, took) = more.panned((30., -20.), SIZE);
        near(took, (30., -20.));
        near(content(panned, (100., 100.)), content(more, (130., 80.)));
        // It stops with the content's edge at the view's: what is left goes
        // on to the page's own scroll area.
        let (end, took) = zoomed.panned((5000., 5000.), SIZE);
        near(content(end, SIZE), SIZE);
        near(took, (800. - 200., 600. - 450.));
        near(end.panned((10., 10.), SIZE).1, (0., 0.));
        let (start, _) = zoomed.panned((-5000., -5000.), SIZE);
        near(content(start, (0., 0.)), (0., 0.));
        // Out about an edge, the view still covers its box.
        let out = end.about(1.2, (0., 0.), SIZE);
        let corner = content(out, (0., 0.));
        assert!(corner.0 >= 0. && corner.1 >= 0., "{corner:?}");
        // 1 to 5, and at 1 no transform at all.
        assert_eq!(more.about(40., elsewhere, SIZE).zoom, MOST);
        assert_eq!(
            more.about(0.2, elsewhere, SIZE).transform(),
            LocalTransform::IDENTITY
        );
    }
}
