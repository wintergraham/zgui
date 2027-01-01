//! Whether windows draw with Direct3D 11 (Windows, the `d3d11` feature;
//! d3d11_frame.rs): the app's to say, GPU by GPU, as drivers differ. Nothing
//! here does anything elsewhere, or under `ZGX_D3D11`, which decides first.
use crate::system::Adapter;
use std::sync::OnceLock;

/// What an app decides and hears about Direct3D 11.
#[derive(Clone, Copy)]
pub struct Host {
    /// Whether to draw with it on this GPU, the one Direct3D 12 would take.
    /// Asked on the thread making the device, just before it does, and again
    /// for each later one: an app that keeps a mark to find a start the driver
    /// crashed in writes it here.
    pub wants: fn(&Adapter) -> bool,
    /// It ended, and windows draw with Direct3D 12 for the rest of the run:
    /// why, and whether that was a failure (no device, a device lost, frames
    /// that never reached the screen) or only not for this run (a driver's
    /// filter). From any thread, once.
    pub ended: fn(why: &str, faulty: bool),
}
static HOST: OnceLock<Host> = OnceLock::new();

/// Let `host` decide, set before the first context is made. Without one
/// Direct3D 11 is off.
pub fn set_host(host: Host) {
    let _ = HOST.set(host);
}
#[cfg(d3d11)]
pub(crate) fn hosted() -> bool {
    HOST.get().is_some()
}
#[cfg(d3d11)]
pub(crate) fn wants(adapter: &Adapter) -> bool {
    HOST.get().is_some_and(|host| (host.wants)(adapter))
}
#[cfg(d3d11)]
pub(crate) fn ended(why: &str, faulty: bool) {
    if let Some(host) = HOST.get() {
        (host.ended)(why, faulty);
    }
}

/// End Direct3D 11 for `why`, a failure the app or its window saw: every
/// window makes its renderer again on Direct3D 12, as after a lost device, when
/// it next draws. Nothing where it isn't drawing.
pub fn end(why: &str) {
    #[cfg(d3d11)]
    crate::d3d11_frame::give_up(why, true);
    #[cfg(not(d3d11))]
    let _ = why;
}
/// `end`, as a driver's filter turned up (`GpuRenderer::presents_filtered`).
pub fn end_for_filter() {
    #[cfg(d3d11)]
    crate::d3d11_frame::give_up(crate::d3d11_frame::FILTERED, false);
}
