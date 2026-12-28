//! The pipelines a window's first frames draw with, made on threads of their
//! own while the host builds its first window (`GpuContext::prepare_in_background`),
//! instead of on the main thread as those frames first meet them.
//!
//! A launch's first frames draw through wgpu while their textures upload
//! (its quads, and a backdrop blur's passes where the interface has one),
//! then, on macOS, encode with Metal directly (`metal_frame`), whose own
//! quads and blur are other pipelines again. Each pipeline is a trip to
//! Metal's compiler service: on an M5 Max launching Zeron, the main thread
//! spent 0.3 to 0.9 s making them, between the window and the first frame
//! that took a key. Made here, in parallel with the host's own work (and
//! with each other: the compiler service runs several at once), they are
//! taken ready, or waited for if one is not done yet, which is never longer
//! than making it then.
//!
//! Only a context prepared in the background (a host's launch) on macOS
//! warms: a context made in place (tests, offscreen renderers, the
//! instruction gate's scenes) and other platforms make their pipelines as
//! their frames meet them, as they always have.
//!
//! A host can hold every compile off its main thread (`hold`), this
//! module's and the compile threads' (`gated`).

use std::cell::{Cell, RefCell};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard,
    atomic::{AtomicU8, Ordering},
};
use std::thread::JoinHandle;

/// A thing being made on a thread of its own, taken once by whoever needs it.
pub(crate) struct Warming<T>(RefCell<Option<Making<T>>>);
struct Making<T> {
    name: &'static str,
    handle: JoinHandle<Option<T>>,
    /// `WAITING`, `STARTED` or `GIVEN_UP`, changed under the gate's lock.
    state: Arc<AtomicU8>,
}
/// Not begun: its thread hasn't been let through the gate.
const WAITING: u8 = 0;
const STARTED: u8 = 1;
/// Taken while the gate held it back: it isn't made at all.
const GIVEN_UP: u8 = 2;

impl<T: Send + 'static> Warming<T> {
    /// `make` started on a thread named for `name`; nothing if no thread
    /// could be had (it is then made as it is met, as without warming).
    /// With `ZGX_PROFILE`, a mark as it is made (`profile::mark`).
    pub(crate) fn start(name: &'static str, make: impl FnOnce() -> T + Send + 'static) -> Self {
        let state = Arc::new(AtomicU8::new(WAITING));
        let begun = state.clone();
        let made = move || {
            let _running = Running::enter(|| {
                let _ =
                    begun.compare_exchange(WAITING, STARTED, Ordering::Relaxed, Ordering::Relaxed);
            });
            if begun.load(Ordering::Relaxed) == GIVEN_UP {
                return None;
            }
            let made = make();
            zgx::profile::mark(&format!("warm {name} made"));
            Some(made)
        };
        Self(RefCell::new(
            std::thread::Builder::new()
                .name(format!("zgx warm {name}"))
                .spawn(made)
                .ok()
                .map(|handle| Making {
                    name,
                    handle,
                    state,
                }),
        ))
    }

    /// What was made, waited for if it is still being made; `None` if it was
    /// taken already, never started, held back (`hold`: whoever holds may be
    /// this thread, and waiting would never end), or its thread panicked.
    /// With `ZGX_PROFILE`, a frame that waits says so.
    pub(crate) fn take(&self) -> Option<T> {
        let Making {
            name,
            handle,
            state,
        } = self.0.borrow_mut().take()?;
        {
            let gate = gate();
            if gate.held > 0
                && (state.compare_exchange(WAITING, GIVEN_UP, Ordering::Relaxed, Ordering::Relaxed))
                    .is_ok()
            {
                return None;
            }
        }
        if !handle.is_finished() {
            zgx::profile::mark(&format!("waiting for warm {name}"));
        }
        handle.join().ok().flatten()
    }
}

impl<T> Default for Warming<T> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

/// The quad pipelines every wgpu frame draws with (`QuadPipelines`), for
/// the target's format: over and replacing, full and basic.
pub(crate) struct Quads {
    pub(crate) shader: wgpu::ShaderModule,
    pub(crate) plain: wgpu::RenderPipeline,
    pub(crate) plain_clear: wgpu::RenderPipeline,
    pub(crate) basic: wgpu::RenderPipeline,
    pub(crate) basic_clear: wgpu::RenderPipeline,
}

impl Quads {
    pub(crate) fn make(device: &wgpu::Device, layout: &wgpu::PipelineLayout) -> Self {
        let shader = crate::quad_shader(device);
        let pipeline =
            |blend, stage| crate::quad_pipeline(device, &shader, layout, blend, None, stage);
        Self {
            plain: pipeline(Some(crate::OVER), crate::Stage::Plain),
            plain_clear: pipeline(None, crate::Stage::Plain),
            basic: pipeline(Some(crate::OVER), crate::Stage::Basic),
            basic_clear: pipeline(None, crate::Stage::Basic),
            shader,
        }
    }
}

/// What a launch's context warms: each started as the device is made.
#[derive(Default)]
pub(crate) struct Warm {
    pub(crate) quads: Warming<Quads>,
    pub(crate) blur: Warming<crate::BlurPipelines>,
    #[cfg(target_os = "macos")]
    pub(crate) metal: Warming<Option<crate::metal_frame::Parts>>,
}

impl Warm {
    /// Start making them, each on a thread of its own.
    pub(crate) fn start(device: &wgpu::Device, quad_layout: &wgpu::PipelineLayout) -> Self {
        let (d, layout) = (device.clone(), quad_layout.clone());
        let quads = Warming::start("quads", move || Quads::make(&d, &layout));
        let d = device.clone();
        let blur = Warming::start("blur", move || crate::BlurPipelines::new(&d));
        #[cfg(target_os = "macos")]
        let metal = {
            let d = device.clone();
            Warming::start("metal", move || {
                crate::metal_frame::Parts::make_with_blur(&d).ok()
            })
        };
        // The scroll copy's, which a window's second frame may draw with:
        // compiled and let go, Metal keeps it for when it is made again.
        let d = device.clone();
        drop(Warming::start("copy", move || {
            crate::copy_offset_pipeline(&d)
        }));
        Self {
            quads,
            blur,
            #[cfg(target_os = "macos")]
            metal,
        }
    }
}

/// Held while the host starts something no other thread may run beside:
/// compiles already running finish first and new ones wait until it's
/// dropped (`hold`). Ask holds it while Chromium starts in its process:
/// Chromium puts its allocator in then, and a thread allocating at that
/// moment crashed one first launch in a few.
pub struct Hold(());

#[derive(Default)]
struct Gate {
    held: usize,
    running: usize,
}
static GATE: Mutex<Gate> = Mutex::new(Gate {
    held: 0,
    running: 0,
});
static GATE_MOVED: Condvar = Condvar::new();
fn gate() -> MutexGuard<'static, Gate> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}
fn wait(held: MutexGuard<'static, Gate>) -> MutexGuard<'static, Gate> {
    GATE_MOVED.wait(held).unwrap_or_else(|e| e.into_inner())
}

/// Pause the compiles off the main thread: returns once none is running.
pub fn hold() -> Hold {
    let mut gate = gate();
    gate.held += 1;
    while gate.running > 0 {
        gate = wait(gate);
    }
    Hold(())
}
impl Drop for Hold {
    fn drop(&mut self) {
        gate().held -= 1;
        GATE_MOVED.notify_all();
    }
}

thread_local! {
    /// This thread is through the gate already (`Running`).
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}
/// A compile let through the gate, counted until it ends (or panics).
struct Running(bool);
impl Running {
    /// Wait for the gate, then `then` under its lock. A compile inside
    /// another goes straight through: `hold` waits for the outer one.
    fn enter(then: impl FnOnce()) -> Self {
        if INSIDE.get() {
            then();
            return Self(false);
        }
        let mut gate = gate();
        while gate.held > 0 {
            gate = wait(gate);
        }
        gate.running += 1;
        then();
        INSIDE.set(true);
        Self(true)
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.0 {
            INSIDE.set(false);
            gate().running -= 1;
            GATE_MOVED.notify_all();
        }
    }
}
/// `f`, once nothing holds compiles off (`hold`).
pub(crate) fn gated<T>(f: impl FnOnce() -> T) -> T {
    let _running = Running::enter(|| {});
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test: the gate is the process's.
    #[test]
    fn a_hold_keeps_compiles_waiting_and_nothing_waits_on_itself() {
        let held = hold();
        let (send, receive) = std::sync::mpsc::channel();
        let job = std::thread::spawn(move || gated(|| gated(|| send.send(()).unwrap())));
        let warming = Warming::start("test", || 1);
        assert!(
            (receive.recv_timeout(std::time::Duration::from_millis(50))).is_err(),
            "a compile ran while held"
        );
        // Taken by whoever holds: made there instead of waited for.
        assert_eq!(warming.take(), None);
        drop(held);
        receive.recv().unwrap();
        job.join().unwrap();
        assert_eq!(Warming::start("test", || 2).take(), Some(2));
        // A compile that panics lets the next hold through.
        let _ = std::thread::spawn(|| gated::<()>(|| panic!("a compile's own"))).join();
        drop(hold());
    }
}
