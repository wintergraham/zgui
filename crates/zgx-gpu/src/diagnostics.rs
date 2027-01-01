//! What the GPU did this run, for an app's crash and bug reports: the adapter
//! drawn with, how windows present, and counts of what went wrong (lost
//! devices, swap chains lost or out of date, acquisitions timed out). A fault
//! that shows on one machine alone is read from these, not reproduced.
//! Nothing here writes to stderr: an app's output stays its own (probes
//! read it), and `summary` is there for whoever wants it in a log.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

static ADAPTER: Mutex<Option<String>> = Mutex::new(None);
static PRESENTATION: Mutex<Option<String>> = Mutex::new(None);
static DEVICES_LOST: AtomicU64 = AtomicU64::new(0);
static SURFACES_LOST: AtomicU64 = AtomicU64::new(0);
static SURFACES_OUTDATED: AtomicU64 = AtomicU64::new(0);
static ACQUIRE_TIMEOUTS: AtomicU64 = AtomicU64::new(0);
static PRESENTS: AtomicU64 = AtomicU64::new(0);
static OCCLUDED: AtomicU64 = AtomicU64::new(0);
static UNOCCLUDED: AtomicU64 = AtomicU64::new(0);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
static HELD: Mutex<Option<&'static str>> = Mutex::new(None);
/// The last scale a window renderer drew at, as `f32` bits (0: none yet).
static SCALE: AtomicU32 = AtomicU32::new(0);

/// Counts since the process started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Devices lost (a driver reset or timeout, a GPU removed or updated).
    pub devices_lost: u64,
    /// Window surfaces lost and made again.
    pub surfaces_lost: u64,
    /// Window surfaces out of date (a resize raced the frame) and configured again.
    pub surfaces_outdated: u64,
    /// Frames whose surface gave no buffer in time.
    pub acquire_timeouts: u64,
    /// Frames presented and seen.
    pub presents: u64,
    /// Presents the window couldn't be seen for (minimized, covered, its
    /// display asleep or locked): drawing stops until it can be again.
    pub occluded: u64,
    /// Windows that stopped drawing as occluded and were found visible again
    /// by asking (no resize or repaint from the system said so).
    pub unoccluded: u64,
}

/// What went wrong so far.
pub fn counts() -> Counts {
    Counts {
        devices_lost: DEVICES_LOST.load(Ordering::Relaxed),
        surfaces_lost: SURFACES_LOST.load(Ordering::Relaxed),
        surfaces_outdated: SURFACES_OUTDATED.load(Ordering::Relaxed),
        acquire_timeouts: ACQUIRE_TIMEOUTS.load(Ordering::Relaxed),
        presents: PRESENTS.load(Ordering::Relaxed),
        occluded: OCCLUDED.load(Ordering::Relaxed),
        unoccluded: UNOCCLUDED.load(Ordering::Relaxed),
    }
}

/// The last error presenting or drawing a window's frame, if there was one.
pub fn last_error() -> Option<String> {
    LAST_ERROR.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Why a window last skipped drawing a frame (zero size, hidden, minimized,
/// occluded), or None once it drew one.
pub fn held() -> Option<&'static str> {
    *HELD.lock().unwrap_or_else(|p| p.into_inner())
}

/// For the window host: that a frame was skipped for `reason`, or drawn (None).
pub fn set_held(reason: Option<&'static str>) {
    let mut slot = HELD.lock().unwrap_or_else(|p| p.into_inner());
    if *slot != reason {
        *slot = reason;
    }
}

/// For the window host: a present or frame that failed.
pub fn failed(error: &str) {
    *LAST_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = Some(error.chars().take(300).collect());
}

/// For the window host: an occluded window found visible again by asking.
pub fn unoccluded() {
    UNOCCLUDED.fetch_add(1, Ordering::Relaxed);
}

/// The adapter the last context opened: name, kind, backend and driver.
pub fn adapter() -> Option<String> {
    ADAPTER.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// How the last window renderer made presents: its swap chain or surface,
/// format, alpha and present mode.
pub fn presentation() -> Option<String> {
    PRESENTATION
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// The scale (device pixels a point) a window last drew at: 1.25 and 1.5
/// put edges on half pixels.
pub fn scale() -> Option<f32> {
    let bits = SCALE.load(Ordering::Relaxed);
    (bits != 0).then(|| f32::from_bits(bits))
}

/// Everything above on one line, for a log or a report.
pub fn summary() -> String {
    let c = counts();
    format!(
        "adapter: {}; presents: {} at scale {}; frames presented {}, occluded {}, found visible {}; devices lost {}, surfaces lost {}, out of date {}, acquire timeouts {}; held: {}; last error: {}",
        adapter().as_deref().unwrap_or("none yet"),
        presentation().as_deref().unwrap_or("none yet"),
        scale().map_or("none yet".into(), |s| s.to_string()),
        c.presents,
        c.occluded,
        c.unoccluded,
        c.devices_lost,
        c.surfaces_lost,
        c.surfaces_outdated,
        c.acquire_timeouts,
        held().unwrap_or("no"),
        last_error().as_deref().unwrap_or("none"),
    )
}

pub(crate) fn presented(seen: bool) {
    if seen { &PRESENTS } else { &OCCLUDED }.fetch_add(1, Ordering::Relaxed);
}

/// `with`: what draws, where it isn't wgpu (whose backend is then a stand-in).
pub(crate) fn opened(info: &wgpu::AdapterInfo, with: Option<&str>) {
    let backend = with.map_or_else(|| format!("{:?}", info.backend), str::to_owned);
    let line = format!(
        "{} ({:?}, {backend}, driver {} {}, vendor {:#06x} device {:#06x})",
        info.name,
        info.device_type,
        info.driver,
        info.driver_info,
        info.vendor,
        info.device,
    );
    *ADAPTER.lock().unwrap_or_else(|p| p.into_inner()) = Some(line);
}

pub(crate) fn presenting(how: String) {
    let mut slot = PRESENTATION.lock().unwrap_or_else(|p| p.into_inner());
    if slot.as_deref() != Some(how.as_str()) {
        *slot = Some(how);
    }
}

pub(crate) fn scaled(scale: f32) {
    SCALE.store(scale.to_bits(), Ordering::Relaxed);
}
pub(crate) fn device_lost() {
    DEVICES_LOST.fetch_add(1, Ordering::Relaxed);
}
pub(crate) fn surface_lost() {
    SURFACES_LOST.fetch_add(1, Ordering::Relaxed);
}
pub(crate) fn surface_outdated() {
    SURFACES_OUTDATED.fetch_add(1, Ordering::Relaxed);
}
pub(crate) fn acquire_timeout() {
    ACQUIRE_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
}
