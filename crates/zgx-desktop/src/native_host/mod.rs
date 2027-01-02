//! A window's native views (web pages, platform views) composited with its
//! zgx content; see `zgx::native_view` for the model.
//!
//! Each frame, after layout: split the scene's paint into the base plane (the
//! window renderer, under native views) and the overlay plane (a second
//! renderer presenting into a layer above them, sized to the overlay paint);
//! then present both planes and move the native views and the platform
//! backdrops under overlay glass in one Core Animation transaction (macOS)
//! or DirectComposition commit (Windows, with the `webview2` feature), so
//! they never drift a frame apart. A window without native views does none
//! of it. On Linux (the `webkitgtk` feature) pages are images in the
//! window's own paint instead (`webkitgtk.rs`), and none of this applies.
#[cfg(all(windows, not(feature = "webview2")))]
mod child;
#[cfg(all(windows, feature = "webview2"))]
mod dcomp;
#[cfg(all(target_os = "macos", feature = "ghostty"))]
mod ghostty;
#[cfg(any(all(target_os = "macos", feature = "ghostty"), test))]
mod ghostty_colors;
#[cfg(all(target_os = "linux", feature = "webkitgtk"))]
mod gtk;
#[cfg(all(unix, feature = "ladybird"))]
pub(crate) mod ladybird;
#[cfg(all(target_os = "linux", feature = "webkitgtk"))]
pub(crate) mod webkitgtk;
#[cfg(all(target_os = "macos", feature = "ghostty"))]
pub(crate) use ghostty::processes_changed;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::modifiers_watched;
#[cfg(target_os = "macos")]
mod webkit;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(all(windows, feature = "webview2"))]
mod webview2;
#[cfg(any(all(windows, feature = "webview2"), test))]
mod webview2_keys;

use std::rc::Rc;
use zgx::{
    native_view::{NativeViews, PlaneSplit, PointerStep},
    scene::{Rect, Scene},
    widgets::Ui,
};

#[cfg(target_os = "macos")]
pub use macos::{BackdropReport, NativeDiagnostics, NativeViewReport};
#[cfg(target_os = "macos")]
pub(crate) use macos::{
    commit_now, disable_cursor_rects, native_view_at, set_cursor, shield_drags, show_cursor,
};
#[cfg(target_os = "macos")]
pub(crate) type NativeDiagnosticsHandle = NativeDiagnostics;
#[cfg(not(target_os = "macos"))]
pub(crate) type NativeDiagnosticsHandle = Rc<()>;

#[cfg(all(windows, feature = "webview2"))]
use dcomp as platform;
#[cfg(target_os = "macos")]
use macos as platform;

/// How long frames keep to the plain layer after native views move (see
/// `GpuRenderer::present_plain_for`): long enough to cover a scroll's
/// momentum or an animation's frames in between.
#[cfg(target_os = "macos")]
const SYNCED: std::time::Duration = std::time::Duration::from_millis(500);

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Copy, PartialEq)]
struct PlanKey {
    scene: [u64; 4],
    registrations: u64,
    viewport: Rect,
    scale: f32,
    zoom: f32,
}

pub(crate) struct NativeHost {
    pub natives: NativeViews,
    /// Shared with the window's context (`WindowContext::native_diagnostics`).
    pub diagnostics: NativeDiagnosticsHandle,
    split: Rc<PlaneSplit>,
    #[cfg(any(target_os = "macos", windows))]
    planned: Option<PlanKey>,
    /// `split` in the zoomed window's points, where the platform places its
    /// views (`PlaneSplit::zoomed`); `split` itself at 100%.
    #[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
    placed: Rc<PlaneSplit>,
    /// The window's zoom (`Ui::zoom`) at the last plan.
    #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
    zoom: f32,
    /// The window's DirectComposition tree, made with its renderer.
    #[cfg(all(windows, feature = "webview2"))]
    composition: Option<Rc<dcomp::Composition>>,
    #[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
    surfaces: Option<platform::Surfaces>,
    #[cfg(all(windows, not(feature = "webview2")))]
    surfaces: Option<child::Surfaces>,
    #[cfg(target_os = "linux")]
    surfaces: Option<x11::Surfaces>,
    #[cfg(any(target_os = "macos", windows))]
    overlay: Option<zgx_gpu::GpuRenderer>,
    /// The overlay renderer drew this frame (present it).
    #[cfg(any(target_os = "macos", windows))]
    overlay_drawn: bool,
    /// The scale the overlay renderer and its layer were made for.
    #[cfg(any(target_os = "macos", windows))]
    overlay_scale: f32,
    /// The overlay layer shows its plane (it had paint at the last present).
    #[cfg(any(target_os = "macos", windows))]
    overlay_live: bool,
    /// Overlay renders and presents counted for `ZGX_GPU_DIAG=1`.
    #[cfg(target_os = "macos")]
    diag_overlay_renders: u64,
    #[cfg(target_os = "macos")]
    diag_overlay_presents: u64,
    #[cfg(target_os = "macos")]
    diag_applies: u64,
    /// Native geometry changed and has not been applied yet.
    #[cfg_attr(
        not(any(target_os = "macos", all(windows, feature = "webview2"))),
        allow(dead_code)
    )]
    pending: bool,
    /// Since when a child window has waited to hide (child.rs `retiring`): it hides a refresh later.
    #[cfg(all(windows, not(feature = "webview2")))]
    retire_since: Option<std::time::Instant>,
    /// What clip views' hit tests consult (macOS's clip views).
    #[cfg_attr(
        not(any(target_os = "macos", all(windows, feature = "webview2"))),
        allow(dead_code)
    )]
    scene: std::rc::Weak<std::cell::RefCell<Scene>>,
    #[cfg_attr(
        not(any(target_os = "macos", all(windows, feature = "webview2"))),
        allow(dead_code)
    )]
    input: zgx::input::InputDispatcher,
    /// The window's runtime, for the modifier keys a page's focus hides
    /// from winit (macOS's `Router::runtime`).
    #[cfg(target_os = "macos")]
    runtime: zgx::reactive::WeakRuntime,
    _waker: zgx::native_view::WakerGuard,
    /// Wakes the window when WebKitGTK's thread has something for it.
    #[cfg(all(target_os = "linux", feature = "webkitgtk"))]
    _pages_waker: webkitgtk::WakerGuard,
    /// Wakes the window when the Ladybird host has something for it.
    #[cfg(all(unix, feature = "ladybird"))]
    _ladybird_waker: ladybird::WakerGuard,
}

impl NativeHost {
    pub fn new(ui: &Ui, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let wake = std::sync::Arc::new(wake);
        let natives = NativeViews::new();
        // Pages go in DirectComposition visuals, which only Direct3D 12
        // presents into: a `WGPU_BACKEND` without it leaves them placeholders.
        #[cfg(all(windows, feature = "webview2"))]
        let supported = webview2::available()
            && std::env::var("WGPU_BACKEND").map_or(true, |backends| {
                let backends = backends.to_ascii_lowercase();
                backends.contains("dx12") || backends.contains("d3d12")
            });
        #[cfg(not(all(windows, feature = "webview2")))]
        // Linux: X11 windows (XWayland included); a Wayland window turns it off at its first plan.
        let supported = cfg!(any(target_os = "macos", windows, target_os = "linux"));
        natives.set_supported(supported);
        #[cfg(target_os = "macos")]
        natives.set_glass_supported(macos::glass_available());
        Self {
            natives,
            diagnostics: Default::default(),
            split: Rc::new(PlaneSplit::default()),
            #[cfg(any(target_os = "macos", windows))]
            planned: None,
            #[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
            placed: Rc::new(PlaneSplit::default()),
            #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
            zoom: 1.,
            #[cfg(all(windows, feature = "webview2"))]
            composition: None,
            #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
            surfaces: None,
            #[cfg(any(target_os = "macos", windows))]
            overlay: None,
            #[cfg(any(target_os = "macos", windows))]
            overlay_drawn: false,
            #[cfg(any(target_os = "macos", windows))]
            overlay_scale: 0.,
            #[cfg(any(target_os = "macos", windows))]
            overlay_live: false,
            #[cfg(target_os = "macos")]
            diag_overlay_renders: 0,
            #[cfg(target_os = "macos")]
            diag_overlay_presents: 0,
            #[cfg(target_os = "macos")]
            diag_applies: 0,
            pending: false,
            #[cfg(all(windows, not(feature = "webview2")))]
            retire_since: None,
            scene: Rc::downgrade(&ui.scene),
            input: ui.input.clone(),
            #[cfg(target_os = "macos")]
            runtime: ui.runtime.downgrade(),
            #[cfg(all(target_os = "linux", feature = "webkitgtk"))]
            _pages_waker: webkitgtk::add_waker(wake.clone()),
            #[cfg(all(unix, feature = "ladybird"))]
            _ladybird_waker: ladybird::add_waker(wake.clone()),
            _waker: zgx::native_view::set_waker(move || wake()),
        }
    }
    /// The window's renderer, sharing `context` when given. On Windows with
    /// web views, it presents into the base visual of a DirectComposition
    /// tree of the window's own, so pages and the overlay plane can go above it.
    pub fn renderer_for(
        &mut self,
        window: std::sync::Arc<winit::window::Window>,
        context: Option<&zgx_gpu::GpuContext>,
        transparent: bool,
    ) -> Result<zgx_gpu::GpuRenderer, zgx_gpu::GpuError> {
        // A window takes one target: the last one goes first.
        #[cfg(all(windows, feature = "webview2"))]
        if self.natives.supported() {
            self.surfaces = None;
            self.planned = None;
            self.composition = None;
            match dcomp::Composition::new(&window) {
                Ok(composition) => match zgx_gpu::GpuRenderer::for_window_visual(
                    window.clone(),
                    composition.base.clone(),
                    composition.device.clone(),
                    context,
                ) {
                    Ok(renderer) => {
                        self.composition = Some(Rc::new(composition));
                        return Ok(renderer);
                    }
                    // Another shared context may suit the window: the caller tries it.
                    Err(error) if error.is_surface_incompatible() => return Err(error),
                    // No Direct3D 12 (Vulkan presents to the window, not to
                    // visuals): the window as without native views.
                    Err(error) => {
                        eprintln!("zgx: native views unavailable: {error}");
                        drop(composition);
                        self.natives.set_supported(false);
                    }
                },
                Err(error) => {
                    eprintln!("zgx: native views unavailable: {error}");
                    self.natives.set_supported(false);
                }
            }
        }
        zgx_gpu::GpuRenderer::for_window_with_transparency(window, context, transparent)
    }
    /// Whether this window has native views to keep up (now or last frame,
    /// one that was hidden included: its view is still to be taken out).
    pub fn active(&self) -> bool {
        !self.natives.is_empty() || !self.split.is_empty() || !self.split.mounts().is_empty()
    }
    /// Whether a native view now on show splits the window into planes. One
    /// hidden with its tab, or its panel, keeps its place in `active` and splits
    /// nothing. (Only macOS asks: its caret is Core Animation's.)
    #[cfg(target_os = "macos")]
    pub fn splits_planes(&self) -> bool {
        !self.split.is_empty()
    }
    /// Whether `node` is a native view's node (pointer over the page: the
    /// platform view owns the cursor).
    pub fn is_native(&self, node: zgx::scene::NodeId) -> bool {
        self.natives.contains(node)
    }
    /// The pointer moved to window point `(x, y)` (the host's own report):
    /// what zgx hears of it (see `NativePointer`). `held`: a press of
    /// zgx's follows the pointer.
    pub fn pointer_moved(&self, x: f32, y: f32, held: bool) -> PointerStep {
        #[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
        if let Some(surfaces) = &self.surfaces {
            let (step, report) = surfaces.router().track(x, y, held);
            report.apply();
            return step;
        }
        let _ = (x, y, held);
        PointerStep::Move
    }
    /// The pointer left the window, or the window went to the back.
    pub fn pointer_left(&self) {
        #[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
        if let Some(surfaces) = &self.surfaces {
            surfaces.router().pointer.left().apply();
        }
    }
    /// Whether the pointer is over a native view taking input (it shows
    /// its own cursor).
    pub fn pointer_over_native(&self) -> bool {
        #[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
        if let Some(surfaces) = &self.surfaces {
            return surfaces.router().pointer.over().is_some();
        }
        false
    }
    /// Where the pointer last moved to that the host did not hear itself
    /// (a native view had keyboard focus, so AppKit sent the move there).
    pub fn take_unheard_pointer(&self) -> Option<(f32, f32)> {
        #[cfg(target_os = "macos")]
        if let Some(surfaces) = &self.surfaces {
            return surfaces.router().unheard.take();
        }
        None
    }
    /// A press zgx takes: on Windows' child windows, keyboard focus leaves a
    /// native view for the window (AppKit and the composition hosts move it
    /// themselves).
    pub fn pointer_down(&mut self) {
        #[cfg(any(all(windows, not(feature = "webview2")), target_os = "linux"))]
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.pointer_down();
        }
    }
    /// Only cache the walk. Even an unchanged split must be installed
    /// on a new renderer, and native surfaces can have pending work.
    #[cfg(any(target_os = "macos", windows))]
    fn split_for(
        &self,
        scene: &Scene,
        scale: f32,
        zoom: f32,
    ) -> (PlanKey, Rc<PlaneSplit>, Vec<Rect>) {
        let key = PlanKey {
            scene: scene.plane_revisions(),
            registrations: self.natives.revision(),
            viewport: scene.bounds(scene.root()),
            scale,
            zoom,
        };
        if self.planned == Some(key) {
            return (key, self.split.clone(), Vec::new());
        }
        // One node a page: the one that shows (`shown_nodes`).
        let (split, damage) =
            PlaneSplit::compute(scene, &self.natives.shown_nodes(scene), &self.split);
        (key, Rc::new(split), damage)
    }
    /// Whether the overlay plane holds what a long idle gives back
    /// (`rest_late`): a glyph atlas it grew, or hidden, layers.
    pub fn rests_late(&self) -> bool {
        #[cfg(any(target_os = "macos", windows))]
        return self.overlay.as_ref().is_some_and(|overlay| {
            overlay.atlas_grown() || !self.overlay_live && overlay.holds_layers()
        });
        #[cfg(not(any(target_os = "macos", windows)))]
        false
    }
    /// The overlay plane's glyph atlas given back as the window's own is
    /// (`GpuRenderer::trim_atlas`), and while it is hidden its layers: a
    /// closed dialog's stay otherwise, as a hidden plane draws no frame that
    /// would drop them.
    pub fn rest_late(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(overlay) = &mut self.overlay {
            if !self.overlay_live {
                overlay.drop_layers();
            }
            overlay.trim_atlas();
        }
    }
    /// The native views went away with the window (suspend/recreate).
    pub fn suspend(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.overlay = None;
            self.surfaces = None;
            self.planned = None;
            self.overlay_live = false;
            self.overlay_drawn = false;
        }
        #[cfg(all(windows, feature = "webview2"))]
        {
            self.composition = None;
        }
        #[cfg(target_os = "linux")]
        {
            self.surfaces = None;
        }
        self.split = Rc::new(PlaneSplit::default());
        #[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
        {
            self.placed = self.split.clone();
        }
        self.natives.set_split(self.split.clone());
    }
}

#[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
impl NativeHost {
    /// After the scene's flush: split this frame's paint around native views
    /// and give each plane's renderer its part, at content `scale` in a
    /// window at `zoom` (`Ui::zoom`; native views are placed in its points).
    /// Returns damage the split adds (paint that moved between planes
    /// repaints on both).
    pub fn plan(
        &mut self,
        scene: &Scene,
        window: &winit::window::Window,
        renderer: &mut zgx_gpu::GpuRenderer,
        scale: f32,
        zoom: f32,
    ) -> Result<Vec<Rect>, zgx_gpu::GpuError> {
        // Unsupported (no runtime, no surfaces): native nodes paint placeholders.
        if !self.active() || !self.natives.supported() {
            renderer.present_with_native_views(false);
            return Ok(Vec::new());
        }
        if self.surfaces.is_none() {
            let router = platform::Router {
                scene: self.scene.clone(),
                input: self.input.clone(),
                natives: self.natives.clone(),
                pointer: Default::default(),
                #[cfg(target_os = "macos")]
                unheard: Default::default(),
                zoom: std::cell::Cell::new(1.),
                #[cfg(target_os = "macos")]
                runtime: self.runtime.clone(),
            };
            #[cfg(target_os = "macos")]
            let surfaces = macos::Surfaces::new(window, router);
            #[cfg(all(windows, feature = "webview2"))]
            let surfaces = match &self.composition {
                Some(composition) => dcomp::Surfaces::new(window, composition.clone(), router),
                None => Err("the window presents through no visual of zgx's".into()),
            };
            match surfaces {
                Ok(surfaces) => {
                    #[cfg(target_os = "macos")]
                    surfaces.report_to(&self.diagnostics);
                    self.surfaces = Some(surfaces);
                }
                Err(error) => {
                    eprintln!("zgx: native views unavailable: {error}");
                    self.natives.set_supported(false);
                    renderer.present_with_native_views(false);
                    return Ok(Vec::new());
                }
            }
        }
        let (key, split, damage) = self.split_for(scene, scale, zoom);
        // Frames go with native geometry in one transaction only while a native
        // view actually shows (`!split.is_empty()`). When the last native view
        // unmounts or hides, `moved` still schedules `present_plain_for(SYNCED)`
        // for the transitional commit, and `with_natives` clears immediately so
        // `CAMetalLayer` drawables resume once no native view is visible.
        renderer.present_with_native_views(!split.is_empty());
        let surfaces = self.surfaces.as_mut().expect("made above");
        // A new zoom moves every view without the split changing.
        let rezoomed = self.zoom != zoom;
        if rezoomed {
            self.zoom = zoom;
            surfaces.set_zoom(zoom);
        }
        // Views to attach, take out or swap, which a hidden one needs with
        // nothing moved: it paints nothing, so no frame may come of it.
        let remounted = split.mounts() != self.split.mounts()
            || self
                .planned
                .is_none_or(|planned| planned.registrations != key.registrations);
        let moved = surfaces.differs(&split, &self.split) || rezoomed || remounted
            || self.planned.is_some_and(|old| old.scale != scale);
        if moved {
            self.pending = true;
            #[cfg(target_os = "macos")]
            renderer.present_plain_for(SYNCED);
        }
        if split.is_empty() {
            renderer.clear_plane();
        } else {
            renderer.set_plane(split.clone(), zgx::native_view::Plane::Base);
            #[cfg(target_os = "macos")]
            if split.has_overlay() {
                // Base and overlay frames show together, in the transaction.
                renderer.present_plain_for(SYNCED);
            }
        }
        // The overlay plane: made for the first paint over a native view,
        // kept, and made again for a new display scale (its layer's too).
        // Made again for a new scale, or once the window's renderer was made
        // again on a new device: one left on a lost device fails every frame.
        if self.overlay.as_ref().is_some_and(|overlay| {
            self.overlay_scale != scale || !overlay.is_on(&renderer.context())
        }) {
            self.overlay = None;
            self.overlay_live = false;
        }
        if split.has_overlay() && self.overlay.is_none() {
            self.overlay_scale = scale;
            #[cfg(target_os = "macos")]
            let overlay = zgx_gpu::GpuRenderer::for_overlay_layer(
                // Its layer's pixels to a point: the display's.
                surfaces.overlay_host(scale / zoom),
                &renderer.context(),
                scale,
            )?;
            #[cfg(all(windows, feature = "webview2"))]
            let overlay = surfaces.overlay_renderer(&renderer.context(), scale)?;
            self.overlay = Some(overlay);
        }
        if let Some(overlay) = &mut self.overlay {
            overlay.set_plane(split.clone(), zgx::native_view::Plane::Overlay);
            if let Some(needed) = split.overlay_bounds() {
                let viewport = scene.bounds(scene.root());
                let rect = plane_rect(overlay.plane_rect(), needed, viewport);
                overlay.set_plane_rect(rect);
                if !self.overlay_live {
                    overlay.repaint_all();
                }
            }
        }
        // Zoomed again only when something native moved: the platform
        // reads only native views and backdrops (`differs`), and copying the
        // whole split every frame of a zoomed window cost its sets' and maps'
        // allocations for nothing.
        if zoom == 1. {
            self.placed = split.clone();
        } else if moved {
            self.placed = Rc::new(split.zoomed(zoom));
        }
        self.planned = Some(key);
        self.split = split.clone();
        self.natives.set_split(split);
        Ok(damage)
    }
    /// Render the overlay plane's part of this frame's `damage`.
    pub fn render(&mut self, scene: &Scene, damage: &[Rect]) -> Result<(), zgx_gpu::GpuError> {
        self.overlay_drawn = false;
        if let Some(overlay) = &mut self.overlay
            && self.split.has_overlay()
        {
            overlay.render(scene, damage)?;
            self.overlay_drawn = true;
            #[cfg(target_os = "macos")]
            {
                self.diag_overlay_renders += 1;
            }
        }
        Ok(())
    }
    /// Open the transaction a frame's planes and native geometry commit in.
    pub fn begin(&self) -> Option<platform::Transaction> {
        #[cfg(target_os = "macos")]
        return (self.active() || self.pending).then(macos::Transaction::begin);
        // Also for the frame that takes the last page out (DirectComposition
        // shows nothing until it commits, where Core Animation commits itself).
        #[cfg(all(windows, feature = "webview2"))]
        return self
            .composition
            .as_ref()
            .filter(|_| self.active() || self.pending)
            .map(|composition| dcomp::Transaction::begin(composition.clone()));
    }
    /// Submit any pending overlay GPU work ahead of pacing/synchronization so
    /// base and overlay execute concurrently on the GPU.
    #[cfg(target_os = "macos")]
    pub fn submit_overlay(&mut self) {
        if let Some(overlay) = &mut self.overlay
            && self.split.has_overlay()
            && self.overlay_drawn
        {
            overlay.submit_layer_frame();
        }
    }
    /// Whether native host geometry or registrations have pending work that
    /// requires a draw pass even if the scene has no dirty paint nodes.
    pub fn has_pending(&self) -> bool {
        self.pending
            || self.wants_frame()
            || (self.active()
                && self
                    .planned
                    .is_none_or(|key| key.registrations != self.natives.revision()))
    }
    /// Within `begin`'s transaction: show the overlay plane's frame.
    pub fn present_overlay(&mut self) -> Result<(), zgx_gpu::GpuError> {
        let Some(surfaces) = &mut self.surfaces else {
            return Ok(());
        };
        let live = self.split.has_overlay();
        if live != self.overlay_live {
            zgx_gpu::present_log::log(|| format!("overlay live={live}"));
        }
        if let Some(overlay) = &mut self.overlay
            && live
            && self.overlay_drawn
        {
            overlay.present()?;
            #[cfg(target_os = "macos")]
            {
                self.diag_overlay_presents += 1;
            }
        }
        if let Some(overlay) = &self.overlay {
            let rect = live.then(|| overlay.plane_rect()).flatten();
            zgx_gpu::present_log::log(|| {
                format!("overlay show rect={rect:?} drawn={}", self.overlay_drawn)
            });
            // In the window's points: the zoom's times the plane's.
            let zoom = self.zoom;
            surfaces.show_overlay(
                rect.map(|r| Rect::new(r.x * zoom, r.y * zoom, r.width * zoom, r.height * zoom)),
            );
        }
        if self.overlay_live
            && !live
            && let Some(overlay) = &mut self.overlay
        {
            // Hidden while nothing paints on it: release its IOSurface buffers
            // until something paints over a native view again.
            #[cfg(target_os = "macos")]
            overlay.drop_surfaces();
            #[cfg(not(target_os = "macos"))]
            overlay.trim();
        }
        self.overlay_live = live;
        self.overlay_drawn = false;
        Ok(())
    }
    /// The overlay plane's last frame while it shows, with its rect (points)
    /// and scale: what a picture of the window lays over the base plane's.
    #[cfg(target_os = "macos")]
    pub fn overlay_shown(&self) -> Option<(zgx_gpu::ShownFrame, Rect, f32)> {
        let overlay = self.overlay.as_ref().filter(|_| self.overlay_live)?;
        Some((overlay.shown_frame()?, overlay.plane_rect()?, self.overlay_scale))
    }
    /// Within the frame's transaction: move native views and backdrops to
    /// this frame's placements.
    pub fn apply(&mut self) {
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.apply(&self.natives, &self.placed);
            #[cfg(target_os = "macos")]
            {
                self.diag_applies += 1;
            }
        }
        self.pending = false;
    }
    pub fn wants_frame(&self) -> bool {
        false
    }
    /// Apply geometry that changed in a frame without zgx pixels to show
    /// (a native node moved, painting nothing), in a transaction of its own.
    pub fn flush(&mut self) {
        if self.pending {
            let transaction = self.begin();
            self.apply();
            drop(transaction);
        }
    }
    /// Keep zgx's focus and the page's keyboard focus agreeing (a click in
    /// a page focuses its node; a click on zgx content leaves the page).
    pub fn sync_focus(&mut self, ui: &Ui) {
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.sync_focus(ui, &self.natives);
        }
    }
    /// Diagnostic summary of the current `PlaneSplit` and overlay counters.
    #[cfg(target_os = "macos")]
    pub fn diag_summary(&self) -> (usize, bool, Option<Rect>, usize, u64, u64, u64, u64) {
        (
            self.split.overlay_count(),
            self.overlay_live,
            self.split.overlay_bounds(),
            self.split.backdrops().len(),
            macos::cut_mutations(),
            self.diag_overlay_renders,
            self.diag_overlay_presents,
            self.diag_applies,
        )
    }
    /// What the overlay plane's renderer holds, as areas of its own in a
    /// memory report: the window's renderer's lines have the same names.
    #[cfg(target_os = "macos")]
    pub fn memory(&self, report: &mut zgx::memory::Report) {
        let Some(overlay) = &self.overlay else { return };
        let mut own = zgx::memory::Report::default();
        overlay.memory(&mut own);
        for line in own.lines {
            // (The fonts and the device are shared, and said already.)
            if line.area.starts_with("gpu") && line.name != "device allocated" {
                report.add("overlay", line.name, line.entries, line.bytes);
            }
        }
    }
    /// Release what an idle window does not need.
    pub fn trim(&mut self) {
        if let Some(overlay) = &mut self.overlay {
            #[cfg(target_os = "macos")]
            if !self.overlay_live {
                overlay.drop_surfaces();
                return;
            }
            overlay.trim();
        }
    }
    /// Release additional GPU memory while the window is hidden/occluded.
    pub fn trim_hidden(&mut self) {
        if let Some(overlay) = &mut self.overlay {
            overlay.trim_hidden();
            #[cfg(target_os = "macos")]
            if !self.overlay_live {
                overlay.drop_surfaces();
            }
        }
    }
}

/// Windows without the `webview2` feature: native views are child windows of
/// the zgx window (`child.rs`).
#[cfg(all(windows, not(feature = "webview2")))]
impl NativeHost {
    /// After the scene's flush: split this frame's paint around native views
    /// and give each plane's renderer its part (see the generic host's).
    /// Without the overlay plane's composition, the window's renderer draws
    /// everything, under the child windows.
    pub fn plan(
        &mut self,
        scene: &Scene,
        window: &winit::window::Window,
        renderer: &mut zgx_gpu::GpuRenderer,
        scale: f32,
        zoom: f32,
    ) -> Result<Vec<Rect>, zgx_gpu::GpuError> {
        if !self.active() || !self.natives.supported() {
            return Ok(Vec::new());
        }
        if self.surfaces.is_none() {
            match child::Surfaces::new(window) {
                Ok(surfaces) => self.surfaces = Some(surfaces),
                Err(error) => {
                    eprintln!("zgx: native views unavailable: {error}");
                    self.natives.set_supported(false);
                    return Ok(Vec::new());
                }
            }
        }
        let (key, split, damage) = self.split_for(scene, scale, zoom);
        let surfaces = self.surfaces.as_mut().expect("made above");
        // A new zoom moves every view without the split changing.
        let rezoomed = self.zoom != zoom;
        if rezoomed {
            self.zoom = zoom;
            surfaces.set_zoom(zoom);
        }
        if surfaces.differs(&split, &self.split) || rezoomed {
            self.pending = true;
        }
        if surfaces.cut_outs(scene, &self.input, &split) {
            self.pending = true;
        }
        // Made again for a new scale, or once the window's renderer was made
        // again on a new device: one left on a lost device fails every frame.
        if self.overlay.as_ref().is_some_and(|overlay| {
            self.overlay_scale != scale || !overlay.is_on(&renderer.context())
        }) {
            self.overlay = None;
            self.overlay_live = false;
        }
        if split.has_overlay() && self.overlay.is_none() {
            self.overlay_scale = scale;
            self.overlay = surfaces
                .overlay_renderer(&renderer.context(), scale)
                .transpose()?;
        }
        if split.is_empty() || !surfaces.has_overlay_plane() {
            renderer.clear_plane();
        } else {
            renderer.set_plane(split.clone(), zgx::native_view::Plane::Base);
        }
        if let Some(overlay) = &mut self.overlay {
            overlay.set_plane(split.clone(), zgx::native_view::Plane::Overlay);
            if let Some(needed) = split.overlay_bounds() {
                let viewport = scene.bounds(scene.root());
                let rect = plane_rect(overlay.plane_rect(), needed, viewport);
                overlay.set_plane_rect(rect);
                if !self.overlay_live {
                    overlay.repaint_all();
                }
            }
        }
        self.planned = Some(key);
        self.split = split.clone();
        self.natives.set_split(split);
        Ok(damage)
    }
    /// Render the overlay plane's part of this frame's `damage`.
    pub fn render(&mut self, scene: &Scene, damage: &[Rect]) -> Result<(), zgx_gpu::GpuError> {
        self.overlay_drawn = false;
        if let Some(overlay) = &mut self.overlay
            && self.split.has_overlay()
        {
            overlay.render(scene, damage)?;
            self.overlay_drawn = true;
            #[cfg(target_os = "macos")]
            {
                self.diag_overlay_renders += 1;
            }
        }
        Ok(())
    }
    /// Child windows move as they are told: there is no transaction to open.
    pub fn begin(&self) -> Option<child::Transaction> {
        None
    }
    /// Show the overlay plane's frame at its box.
    pub fn present_overlay(&mut self) -> Result<(), zgx_gpu::GpuError> {
        let Some(surfaces) = &mut self.surfaces else {
            return Ok(());
        };
        let live = self.split.has_overlay();
        if let Some(overlay) = &mut self.overlay
            && live
            && self.overlay_drawn
        {
            overlay.present()?;
            #[cfg(target_os = "macos")]
            {
                self.diag_overlay_presents += 1;
            }
        }
        let rect = self
            .overlay
            .as_ref()
            .and_then(|overlay| live.then(|| overlay.plane_rect()).flatten());
        surfaces.show_overlay(rect);
        surfaces.commit();
        if self.overlay_live
            && !live
            && let Some(overlay) = &mut self.overlay
        {
            // Hidden while nothing paints on it: release its IOSurface buffers
            // until something paints over a native view again.
            #[cfg(target_os = "macos")]
            overlay.drop_surfaces();
            #[cfg(not(target_os = "macos"))]
            overlay.trim();
        }
        self.overlay_live = live;
        self.overlay_drawn = false;
        Ok(())
    }
    /// Move native views to this frame's placements.
    pub fn apply(&mut self) {
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.apply(&self.natives, &self.split);
            // A window out of sight hides at a later apply, once the frame replacing it is on screen.
            self.retire_since = surfaces
                .retiring()
                .then(|| self.retire_since.unwrap_or_else(std::time::Instant::now));
        }
        self.pending = false;
    }
    /// Whether native views have work that needs a draw pass.
    pub fn has_pending(&self) -> bool {
        self.pending || self.wants_frame()
    }
    /// Native views wait on another frame to finish (a window to hide).
    pub fn wants_frame(&self) -> bool {
        self.retire_since.is_some()
    }
    /// Apply geometry that changed in a frame without zgx pixels to show, and
    /// hide a window whose replacement has had a refresh to reach the screen.
    pub fn flush(&mut self) {
        const REFRESH: std::time::Duration = std::time::Duration::from_millis(17);
        // If overlay nodes disappeared without producing base-plane damage,
        // still detach the topmost overlay target immediately so DWM can
        // promote child HWNDs back to DirectFlip/MPO.
        if self.overlay_live && !self.split.has_overlay() {
            if let Some(surfaces) = &mut self.surfaces {
                surfaces.show_overlay(None);
                surfaces.commit();
            }
            if let Some(overlay) = &mut self.overlay {
                overlay.trim();
            }
            self.overlay_live = false;
        }
        if self.pending
            || self
                .retire_since
                .is_some_and(|since| since.elapsed() >= REFRESH)
        {
            self.apply();
        }
    }
    /// Keep zgx's focus and the child windows' keyboard focus agreeing.
    pub fn sync_focus(&mut self, ui: &Ui) {
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.sync_focus(ui, &self.natives);
        }
    }
    /// Release what an idle window does not need.
    pub fn trim(&mut self) {
        if let Some(overlay) = &mut self.overlay {
            #[cfg(target_os = "macos")]
            if !self.overlay_live {
                overlay.drop_surfaces();
                return;
            }
            overlay.trim();
        }
    }
    /// Release additional GPU memory while the window is hidden/occluded.
    pub fn trim_hidden(&mut self) {
        if let Some(overlay) = &mut self.overlay {
            overlay.trim_hidden();
            #[cfg(target_os = "macos")]
            if !self.overlay_live {
                overlay.drop_surfaces();
            }
        }
    }
}

/// Linux under X11: native views are child windows of the zgx window
/// (`x11.rs`). No overlay plane: the window's renderer draws everything,
/// under the child windows, whose shapes leave out overlay boxes that take
/// the pointer.
#[cfg(target_os = "linux")]
impl NativeHost {
    pub fn plan(
        &mut self,
        scene: &Scene,
        window: &winit::window::Window,
        renderer: &mut zgx_gpu::GpuRenderer,
        _scale: f32,
        zoom: f32,
    ) -> Result<Vec<Rect>, zgx_gpu::GpuError> {
        if !self.active() || !self.natives.supported() {
            return Ok(Vec::new());
        }
        if self.surfaces.is_none() {
            match x11::Surfaces::new(window) {
                Ok(surfaces) => self.surfaces = Some(surfaces),
                Err(error) => {
                    eprintln!("zgx: native views unavailable: {error}");
                    self.natives.set_supported(false);
                    return Ok(Vec::new());
                }
            }
        }
        let (split, damage) =
            PlaneSplit::compute(scene, &self.natives.shown_nodes(scene), &self.split);
        let split = Rc::new(split);
        let surfaces = self.surfaces.as_mut().expect("made above");
        let rezoomed = self.zoom != zoom;
        if rezoomed {
            self.zoom = zoom;
            surfaces.set_zoom(zoom);
        }
        let rescaled = surfaces.set_window_scale(window.scale_factor() as f32);
        if surfaces.differs(&split, &self.split) || rezoomed || rescaled {
            self.pending = true;
        }
        if surfaces.cut_outs(scene, &self.input, &split) {
            self.pending = true;
        }
        renderer.clear_plane();
        self.split = split.clone();
        self.natives.set_split(split);
        Ok(damage)
    }
    pub fn render(&mut self, _: &Scene, _: &[Rect]) -> Result<(), zgx_gpu::GpuError> {
        Ok(())
    }
    /// Child windows move as they are told: there is no transaction to open.
    pub fn begin(&self) -> Option<x11::Transaction> {
        None
    }
    pub fn present_overlay(&mut self) -> Result<(), zgx_gpu::GpuError> {
        Ok(())
    }
    pub fn apply(&mut self) {
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.apply(&self.natives, &self.split);
        }
        self.pending = false;
    }
    /// Whether native views have work that needs a draw pass.
    pub fn has_pending(&self) -> bool {
        self.pending || self.wants_frame()
    }
    /// X11 child windows move and hide as they are told: no frame to wait on.
    pub fn wants_frame(&self) -> bool {
        false
    }
    pub fn flush(&mut self) {
        if self.pending {
            self.apply();
        }
    }
    pub fn sync_focus(&mut self, ui: &Ui) {
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.sync_focus(ui, &self.natives);
        }
    }
    /// Whether the keyboard is with the window or a native view in it.
    pub fn has_keyboard(&self) -> bool {
        self.surfaces.as_ref().is_some_and(x11::Surfaces::has_keyboard)
    }
    pub fn trim(&mut self) {}
    pub fn trim_hidden(&mut self) {}
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
impl NativeHost {
    pub fn plan(
        &mut self,
        _: &Scene,
        _: &winit::window::Window,
        _: &mut zgx_gpu::GpuRenderer,
        _: f32,
        _: f32,
    ) -> Result<Vec<Rect>, zgx_gpu::GpuError> {
        Ok(Vec::new())
    }
    pub fn render(&mut self, _: &Scene, _: &[Rect]) -> Result<(), zgx_gpu::GpuError> {
        Ok(())
    }
    pub fn begin(&self) -> Option<()> {
        None
    }
    pub fn present_overlay(&mut self) -> Result<(), zgx_gpu::GpuError> {
        Ok(())
    }
    pub fn apply(&mut self) {}
    pub fn wants_frame(&self) -> bool {
        false
    }
    pub fn has_pending(&self) -> bool {
        false
    }
    pub fn flush(&mut self) {}
    pub fn sync_focus(&mut self, _: &Ui) {}
    pub fn trim(&mut self) {}
    pub fn trim_hidden(&mut self) {}
}

/// The overlay surface's box for overlay paint covering `needed`: the
/// current one while it holds `needed` without being much larger, else
/// `needed` with a margin to grow and move into (an animating popover
/// keeps its surfaces), within the window.
#[cfg(any(target_os = "macos", windows))]
fn plane_rect(current: Option<Rect>, needed: Rect, viewport: Rect) -> Rect {
    let needed = needed
        .intersection(viewport)
        .unwrap_or(Rect::new(viewport.x, viewport.y, 1., 1.));
    if let Some(current) = current
        && contains(current, needed)
        && current.width * current.height <= 3. * (needed.width * needed.height).max(64. * 64.)
    {
        return current;
    }
    let margin = 24f32.max(needed.width.max(needed.height) * 0.1);
    needed
        .expand(margin)
        .intersection(viewport)
        .unwrap_or(needed)
}

#[cfg(any(target_os = "macos", windows))]
fn contains(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x + 0.01
        && outer.y <= inner.y + 0.01
        && outer.x + outer.width >= inner.x + inner.width - 0.01
        && outer.y + outer.height >= inner.y + inner.height - 0.01
}

/// How native views are clipped on macOS (`ZGX_BENCH_NATIVE_CUT`, with aliases
/// `ZGX_NATIVE_CLIP_MODE` / `ASK_GPU_CLIP_MODE`):
/// - `native` (default): fewest nested cut views (1), prune redundant ancestor clips,
///   no mask object on plain rectangles, and uniform/subset rounded corners via native
///   `CALayer.cornerRadius` + `maskedCorners` + `masksToBounds` (no `CALayer.mask` /
///   `CAShapeLayer`).
/// - `legacy`: pre-optimization 4 nested cut views + `CALayer.mask` / `CAShapeLayer`.
/// - `rect`: diagnostic — one rectangular `CALayer.mask` on Cut 0, no content rounding
///   (matches Astra's `ZGX_BENCH_NATIVE_CUT=rect`).
/// - `rect_bounds`: diagnostic — no mask object, native `masksToBounds = true` with
///   `cornerRadius = 0` on the content layer.
/// - `none`: diagnostic — no mask object and no `masksToBounds` / `cornerRadius` at all
///   (matches Astra's `ZGX_BENCH_NATIVE_CUT=none`).
#[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClipMode {
    Legacy,
    Native,
    RectMask,
    RectBounds,
    None,
}

#[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
pub(crate) fn clip_mode() -> ClipMode {
    static MODE: std::sync::OnceLock<ClipMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let raw = zgx::env::var_os("ZGX_BENCH_NATIVE_CUT")
            .or_else(|| zgx::env::var_os("ZGX_NATIVE_CLIP_MODE"))
            .or_else(|| zgx::env::var_os("ASK_GPU_CLIP_MODE"));
        match raw.as_deref().and_then(|v| v.to_str()) {
            Some("legacy") => ClipMode::Legacy,
            Some("rect") => ClipMode::RectMask,
            Some("rect_bounds") => ClipMode::RectBounds,
            Some("none") => ClipMode::None,
            _ => ClipMode::Native,
        }
    })
}

/// `ZGX_BENCH_HIDE_OVERLAY=1` (aliases `ZGX_NO_OVERLAY_PLANE=1` / `ASK_GPU_NO_OVERLAY=1`):
/// keep the native overlay plane hidden while drawing stays unchanged.
#[cfg(target_os = "macos")]
pub(crate) fn no_overlay_plane() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        zgx::env::var_os("ZGX_BENCH_HIDE_OVERLAY").is_some_and(|v| v != "0")
            || zgx::env::var_os("ZGX_NO_OVERLAY_PLANE").is_some_and(|v| v != "0")
            || zgx::env::var_os("ASK_GPU_NO_OVERLAY").is_some_and(|v| v != "0")
    })
}

/// `ZGX_HIDE_IDLE_OVERLAY_VIEWS=0`: keep `ZgxOverlayPlaneView` and `ZgxDragShieldView`
/// unhidden even when unused (legacy behavior for A/B). Default: hide them when idle.
#[cfg(target_os = "macos")]
pub(crate) fn hide_idle_overlay_views() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        zgx::env::var_os("ZGX_HIDE_IDLE_OVERLAY_VIEWS").map_or(true, |v| v != "0")
    })
}

/// `ASK_GPU_PAGE_OPAQUE=1`: mark the native page view's backing `CALayer` opaque.
#[cfg(target_os = "macos")]
pub(crate) fn page_opaque() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| zgx::env::var_os("ASK_GPU_PAGE_OPAQUE").is_some_and(|v| v != "0"))
}

/// `ZGX_GPU_DIAG=1` / `ASK_GPU_DIAG=1`: dump the full window layer tree and per-second
/// draw/render/present/layer-update counters to stderr.
pub(crate) fn gpu_diag_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        zgx::env::var_os("ZGX_GPU_DIAG").is_some_and(|v| v != "0")
            || zgx::env::var_os("ASK_GPU_DIAG").is_some_and(|v| v != "0")
    })
}

/// One shape a native view's cut masks it to, in window coordinates.
#[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Rect(Rect),
    Round(zgx::scene::RoundRect),
}
/// The shapes cutting a box: `clip`, unless every rounded shape lies inside
/// it, then each rounded rectangle; `None` where a level cuts nothing.
///
/// Outside `ClipMode::Legacy`, any ancestor rounded rect that strictly contains
/// an inner rounded rect (or `clip` itself) is pruned so it never adds a
/// redundant `CAShapeLayer` mask pass.
#[cfg(any(target_os = "macos", all(windows, feature = "webview2")))]
fn shapes(clip: Rect, rounded: &[zgx::scene::RoundRect], levels: usize) -> Vec<Option<Shape>> {
    let prune = clip_mode() != ClipMode::Legacy;
    let sharp_clip = zgx::scene::RoundRect {
        rect: clip,
        radii: [0.; 4],
        feather: Default::default(),
    };
    let mut kept: Vec<zgx::scene::RoundRect> = Vec::with_capacity(rounded.len());
    for &round in rounded {
        if !round.radii.iter().any(|r| *r > 0.) {
            continue;
        }
        if prune
            && (zgx::native_view::round_rect_contains(round, sharp_clip)
                || kept
                    .iter()
                    .any(|inner| zgx::native_view::round_rect_contains(round, *inner)))
        {
            continue;
        }
        kept.push(round);
    }
    let mut shapes = Vec::with_capacity(levels);
    if kept.is_empty() || !kept.iter().all(|round| contains(clip, round.rect)) {
        shapes.push(Some(Shape::Rect(clip)));
    }
    shapes.extend(kept.iter().map(|round| Some(Shape::Round(*round))));
    // Deeper nesting than the levels: the outermost go (zgx's own paint
    // keeps two rounded clips too).
    shapes.truncate(levels);
    shapes.resize(levels, None);
    shapes
}
