//! Rendering one presentation plane around native views (`zgx::native_view`).
//!
//! A window with native views presents two planes: the base (its renderer
//! as ever, drawing all paint not above a native view) and, when anything
//! paints above one, an overlay renderer drawing just that paint into
//! surfaces of its own, shown by a layer above the native views. The overlay's
//! surfaces cover only the overlay paint's box (`set_plane_rect`), not the
//! window: its items draw relative to that box, as an isolated layer's do.
//! Both show their frames as plain layer contents, so they change with the
//! native views' geometry in one Core Animation transaction.
//!
//! A popup window's renderer is an overlay renderer drawing one popup root's
//! subtree (`Scene::set_popup`) alone, unclipped by the window, in the popup's
//! box (`set_popup`).
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
use crate::{GpuError, GpuRenderer};
use std::{borrow::Cow, rc::Rc};
use zgx::{
    native_view::{Plane, PlaneSplit},
    scene::{NodeId, PaintItem, Rect, Scene},
};

#[derive(Clone)]
pub(crate) struct PlaneState {
    split: Rc<PlaneSplit>,
    plane: Plane,
    /// A popup window's root: its subtree is all this draws (no split).
    popup: Option<NodeId>,
    /// The overlay surface's box in the window, in logical pixels on whole
    /// device pixels; `None` for the base plane (the whole window).
    rect: Option<Rect>,
}

impl PartialEq for PlaneState {
    fn eq(&self, other: &Self) -> bool {
        self.plane == other.plane
            && self.rect == other.rect
            && self.popup == other.popup
            && (Rc::ptr_eq(&self.split, &other.split) || self.split == other.split)
    }
}

impl GpuRenderer {
    /// A renderer presenting into `host`, a layer of the caller's above the
    /// window's native views (the overlay plane), sharing `context` (its
    /// device, fonts and text caches) with the window's renderer. It draws
    /// nothing until given a plane (`set_plane`) and its box (`set_plane_rect`).
    #[cfg(target_os = "macos")]
    pub fn for_overlay_layer(
        host: objc2::rc::Retained<objc2_quartz_core::CALayer>,
        context: &crate::GpuContext,
        scale: f32,
    ) -> Result<Self, GpuError> {
        let mut renderer = Self::create(None, 1, 1, context)?;
        if renderer.info.backend != wgpu::Backend::Metal {
            return Err(GpuError("overlay planes need the Metal backend".into()));
        }
        renderer.set_scale_factor(scale);
        renderer.layer_present = Some(crate::LayerPresent {
            host: Some(host),
            plain_only: true,
            ..Default::default()
        });
        // A surface of the layer's is the target (`begin_layer_frame`).
        renderer.target = crate::texture(&renderer.device, 1, 1, 1, "retained output placeholder");
        renderer.view = renderer.target.create_view(&Default::default());
        renderer.blit = None;
        renderer.blit_bind = None;
        Ok(renderer)
    }
    /// Draw only `plane`'s paint of `split` from now on. Give every split
    /// computed to each plane's renderer: layers whose division changed lose
    /// their cached textures here.
    pub fn set_plane(&mut self, split: Rc<PlaneSplit>, plane: Plane) {
        if let Some(state) = &self.plane
            && state.popup.is_none()
            && state.plane == plane
            && Rc::ptr_eq(&state.split, &split)
        {
            // A cached plan's changed_layers applied on its first frame.
            return;
        }
        for id in split.changed_layers() {
            self.layers.remove(id);
        }
        let rect = self.plane.as_ref().and_then(|state| state.rect);
        self.plane = Some(PlaneState {
            split,
            plane,
            popup: None,
            rect,
        });
    }
    /// Draw popup root `root`'s subtree alone from now on (a popup window's
    /// renderer), in `rect`, its box in window coordinates (see
    /// `set_plane_rect`). A new root repaints everything.
    pub fn set_popup(&mut self, root: NodeId, rect: Rect) {
        let previous = self.plane.as_ref().and_then(|state| state.popup);
        if previous != Some(root) {
            let rect = self.plane.as_ref().and_then(|state| state.rect);
            self.plane = Some(PlaneState {
                split: Rc::default(),
                plane: Plane::Overlay,
                popup: Some(root),
                rect,
            });
            self.fresh = true;
        }
        self.set_plane_rect(rect);
    }
    /// The popup root this draws (`set_popup`).
    pub(crate) fn plane_popup(&self) -> Option<NodeId> {
        self.plane.as_ref().and_then(|state| state.popup)
    }
    /// Draw everything again (no native views).
    pub fn clear_plane(&mut self) {
        if let Some(state) = self.plane.take()
            && state.rect.is_some()
        {
            self.layer_origin = (0., 0.);
            self.fresh = true;
        }
    }
    /// The overlay plane's box in window coordinates: its surfaces are this
    /// size, its items draw relative to its origin. Snapped out to whole
    /// device pixels. A new origin repaints the plane; a new size makes new
    /// surfaces (the layer shows the last frame until the next).
    pub fn set_plane_rect(&mut self, rect: Rect) {
        let scale = self.scale;
        let left = (rect.x * scale).floor();
        let top = (rect.y * scale).floor();
        let right = ((rect.x + rect.width) * scale).ceil().max(left + 1.);
        let bottom = ((rect.y + rect.height) * scale).ceil().max(top + 1.);
        let snapped = Rect::new(
            left / scale,
            top / scale,
            (right - left) / scale,
            (bottom - top) / scale,
        );
        let Some(state) = &mut self.plane else {
            return;
        };
        if state.rect == Some(snapped) {
            return;
        }
        let moved = state
            .rect
            .is_none_or(|old| (old.x, old.y) != (snapped.x, snapped.y));
        state.rect = Some(snapped);
        self.layer_origin = (snapped.x, snapped.y);
        self.resize((right - left) as u32, (bottom - top) as u32);
        if moved {
            self.fresh = true;
        }
    }
    /// The plane's box (see `set_plane_rect`), in window coordinates.
    pub fn plane_rect(&self) -> Option<Rect> {
        self.plane.as_ref().and_then(|state| state.rect)
    }
    /// Repaint the whole target next frame: its surfaces went unshown (an
    /// overlay plane hidden while nothing painted on it).
    pub fn repaint_all(&mut self) {
        self.fresh = true;
    }
    /// Whether native views share the window. While they do, every frame
    /// shows on the plain layer, in the caller's Core Animation transaction
    /// with the views' moves, and never on the video layer: handing frames
    /// from one to the other left the window empty for a refresh (it
    /// flashed when a tab switch moved the views). The video layer's
    /// steadier pacing is for windows of zgx alone.
    pub fn present_with_native_views(&mut self, #[allow(unused)] natives: bool) {
        #[cfg(target_os = "macos")]
        if let Some(present) = &mut self.layer_present {
            present.with_natives = natives;
        }
    }
    /// Show frames on the plain layer for `duration` from now: they then
    /// change in the caller's Core Animation transaction, with native views
    /// moved in it (the video layer shows frames on its own thread, later).
    pub fn present_plain_for(&mut self, #[allow(unused)] duration: std::time::Duration) {
        #[cfg(target_os = "macos")]
        if let Some(present) = &mut self.layer_present {
            let until = std::time::Instant::now() + duration;
            present.plain_until = Some(present.plain_until.map_or(until, |at| at.max(until)));
        }
    }
    /// An overlay plane's (or active base strip's) origin, when drawing one.
    pub(crate) fn plane_offset(&self) -> Option<(f32, f32)> {
        self.strip_rect
            .or_else(|| self.plane.as_ref().and_then(|state| state.rect))
            .map(|rect| (rect.x, rect.y))
    }
    /// What scroll moves this flush touch, repainted on an overlay plane.
    pub(crate) fn plane_scrolled(&self, scene: &Scene) -> Vec<Rect> {
        let serial = scene.flush_serial();
        scene
            .scroll_moves()
            .iter()
            .filter(|scroll| scroll.serial == serial)
            .map(|scroll| scroll.clip)
            .collect()
    }
    /// `damage` (window coordinates) within an overlay plane's (or active base
    /// strip's) box, in its space; `None` drawing the full base plane.
    pub(crate) fn plane_damage(&self, damage: &[Rect]) -> Option<Vec<Rect>> {
        let rect = self
            .strip_rect
            .or_else(|| self.plane.as_ref().and_then(|state| state.rect))?;
        Some(
            damage
                .iter()
                .filter_map(|damage| damage.intersection(rect))
                .map(|within| {
                    Rect::new(
                        within.x - rect.x,
                        within.y - rect.y,
                        within.width,
                        within.height,
                    )
                })
                .collect(),
        )
    }
    /// `regions` in the plane's space, back in the window's.
    pub(crate) fn plane_world<'r>(&self, regions: &'r [Rect]) -> Cow<'r, [Rect]> {
        match self.plane_offset() {
            None => Cow::Borrowed(regions),
            Some((x, y)) => Cow::Owned(
                regions
                    .iter()
                    .map(|r| Rect::new(r.x + x, r.y + y, r.width, r.height))
                    .collect(),
            ),
        }
    }
    /// Keep `items` (any layer's, window coordinates) this plane draws.
    pub(crate) fn plane_filter(&self, items: &mut Vec<PaintItem<'_>>) {
        if let Some(state) = &self.plane
            && state.popup.is_none()
        {
            state.split.filter(items, state.plane);
        }
    }
    /// Filtering out a parent can leave its children on this plane.
    /// Recorded inheritance stays in window space and in lockstep with
    /// items. A split with holes allows leaf patches but not subtree splices.
    pub(crate) fn divided(&self) -> bool {
        self.plane
            .as_ref()
            .is_some_and(|state| state.plane == Plane::Overlay || state.split.has_overlay())
    }
    pub(crate) fn filter_inherited(
        &self,
        items: &[PaintItem<'_>],
        inherited: &mut Vec<zgx::scene::Inherited>,
    ) {
        if let Some(state) = &self.plane {
            let mut keep = items
                .iter()
                .map(|item| state.split.keeps(item, state.plane));
            inherited.retain(|_| keep.next().unwrap_or(false));
        }
    }
    /// The window's top-level items this plane draws, in its space.
    pub(crate) fn plane_items<'a>(&self, mut items: Vec<PaintItem<'a>>) -> Vec<PaintItem<'a>> {
        self.plane_filter(&mut items);
        let Some((x, y)) = self.plane_offset() else {
            return items;
        };
        zgx::scene::translate_items(&mut items, -x, -y);
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zgx::scene::{Color, Layout, NodeKind, Style, Transform};

    #[test]
    fn cascading_blurs_on_a_native_base_match_a_fresh_draw() {
        let mut scene = Scene::new(160., 80.);
        let root = scene.root();
        scene.set_kind(root, NodeKind::Container(Layout::Overlay));
        let rect = |r| NodeKind::Rect(Color(r, 50, 100, 255));
        let mut draw = |kind, x, width| {
            let id = scene.append(
                root,
                kind,
                Style {
                    width: Some(width),
                    height: Some(32.),
                    ..Default::default()
                },
            );
            scene.set_transform(id, Transform { x, y: 8. });
            id
        };
        draw(rect(1), 0., 160.);
        let patch = draw(rect(30), 14., 5.);
        let filter = || NodeKind::Rect(Color(0, 0, 0, 32));
        let left = draw(filter(), 12.25, 32.);
        let right = draw(filter(), 40.5, 32.);
        let native = draw(NodeKind::Container(Layout::Overlay), 120., 40.);
        scene.set_platform_painted(native, true);
        for id in [left, right] {
            scene.set_effects(
                id,
                zgx::scene::Effects {
                    blur_radius: 3.,
                    ..Default::default()
                },
            );
        }
        scene.flush();
        let (split, _) = PlaneSplit::compute(&scene, &[native], &PlaneSplit::default());
        let split = Rc::new(split);
        let mut gpu = GpuRenderer::new(240, 120).unwrap();
        gpu.set_scale_factor(1.5);
        gpu.set_plane(split.clone(), Plane::Base);
        let full = [scene.bounds(root)];
        gpu.render(&scene, &full).unwrap();
        scene.set_kind(patch, rect(240));
        let expanded = scene.flush().damage;
        assert!(expanded.iter().any(|r| r.intersects(scene.bounds(right))));
        // The host can supply damage independently of Scene::flush.
        // Start with only the patch to exercise the renderer's own walk.
        let damage = [scene.bounds(patch)];
        assert!(!damage.iter().any(|r| r.intersects(scene.bounds(right))));
        let stats = gpu.render(&scene, &damage).unwrap();
        // The second filter replays too, without redrawing the window.
        assert!(stats.damaged_pixels > 50 * 48 && stats.damaged_pixels < 240 * 120);
        let mut fresh = GpuRenderer::new_with_context(240, 120, &gpu.context()).unwrap();
        fresh.set_scale_factor(1.5);
        fresh.set_plane(split, Plane::Base);
        fresh.render(&scene, &full).unwrap();
        assert!(gpu.readback().unwrap() == fresh.readback().unwrap());
    }

    #[test]
    fn retained_frame_native_planes_match_a_fresh_draw() {
        let mut scene = Scene::new(100., 100.);
        let root = scene.root();
        scene.set_kind(root, NodeKind::Container(Layout::Overlay));
        let size = |v| Style {
            width: Some(v),
            height: Some(v),
            ..Default::default()
        };
        let rect = |r| NodeKind::Rect(Color(r, 50, 100, 255));
        let base = scene.append(root, rect(1), size(100.));
        let native = scene.append(root, NodeKind::Container(Layout::Overlay), size(80.));
        scene.set_platform_painted(native, true);
        let parent = scene.append(root, NodeKind::Container(Layout::Overlay), size(60.));
        scene.set_transform(parent, Transform { x: 20., y: 20. });
        let overlay = scene.append(parent, rect(2), size(50.));
        scene.flush();
        let (split, _) = PlaneSplit::compute(&scene, &[native], &PlaneSplit::default());
        let split = Rc::new(split);
        assert!(split.in_overlay(overlay) && !split.in_overlay(base));
        let mut gpu = GpuRenderer::new(100, 100).unwrap();
        let full = [Rect::new(0., 0., 100., 100.)];
        for (plane, id) in [(Plane::Base, base), (Plane::Overlay, overlay)] {
            let setup = |gpu: &mut GpuRenderer| {
                gpu.set_plane(split.clone(), plane);
                if plane == Plane::Overlay {
                    gpu.set_plane_rect(Rect::new(10., 10., 80., 80.));
                }
            };
            setup(&mut gpu);
            gpu.repaint_all();
            gpu.render(&scene, &full).unwrap();
            let key = scene.plane_revisions();
            scene.set_kind(id, rect(91));
            scene.flush();
            assert_eq!(key, scene.plane_revisions());
            setup(&mut gpu);
            assert!(gpu.render(&scene, &full).unwrap().patched_items > 0);
            let mut fresh = GpuRenderer::new_with_context(100, 100, &gpu.context()).unwrap();
            setup(&mut fresh);
            fresh.render(&scene, &full).unwrap();
            assert!(gpu.readback().unwrap() == fresh.readback().unwrap());
        }
        let before = scene.plane_revisions();
        scene.set_kind(overlay, NodeKind::Rect(Color(0, 0, 0, 0)));
        scene.flush();
        assert_ne!(before, scene.plane_revisions());
        let (moved, _) = PlaneSplit::compute(&scene, &[native], &split);
        gpu.set_plane(Rc::new(moved), Plane::Overlay);
        assert_eq!(gpu.render(&scene, &full).unwrap().patched_items, 0);
    }
}
