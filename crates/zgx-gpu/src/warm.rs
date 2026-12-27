<<<<<<< HEAD
//! Shaders compiled ahead, on a few threads of their own, while the launch
//! and the first window hold the main thread (macOS).
//!
//! Metal compiles a library from source in a separate service, about 100 ms
//! each on a first launch (no shader cache yet), and a window's first frame
//! needed a dozen or so, one after another on the main thread: a second and
//! more before anything showed. Compiled here first, they are kept, and
//! Metal finds the same source and pipeline ready when the frame asks for
//! them again (its compiles are cached in the process by source).
//!
//! The service compiles only a few at once: asked for a dozen, every one
//! took several times as long, the main thread's own too. So the jobs queue
//! for `THREADS` workers, most needed first (`Priority`).
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
};

/// Workers compiling ahead: about what Metal's compiler service runs at
/// once without slowing each compile.
const THREADS: usize = 3;

/// Which jobs go first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Priority {
    /// What every frame draws with: the quads' and copies' pipelines.
    Frame = 0,
    /// Layer shaders the scripts made: the first frame often draws one.
    Layers = 1,
    /// Shader fills the scripts made, for wgpu's frames.
    Fills = 2,
    /// The same fills, for frames encoded with Metal directly.
    DirectFills = 3,
    /// What some frames need later: blurs, effects, polylines, image effects.
    Later = 4,
}
const LEVELS: usize = 5;

type Job = Box<dyn FnOnce() -> Option<Box<dyn std::any::Any + Send>> + Send>;

/// The queue of jobs and what they compiled, kept as long as the context:
/// dropped, Metal could let go of it before a frame asks for it.
#[derive(Clone, Default)]
pub(crate) struct Kept(Arc<Shared>);
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    more: Condvar,
}
#[derive(Default)]
struct State {
    items: Vec<Box<dyn std::any::Any + Send>>,
    queued: [VecDeque<Job>; LEVELS],
    /// Jobs queued or running, per priority.
    open: [usize; LEVELS],
    workers: usize,
    closed: bool,
}
impl Kept {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Queue `job` and keep what it makes. The profile marks when the
    /// `Frame` jobs are done ("frame shaders compiled ahead").
    pub(crate) fn spawn<T: Send + 'static>(&self, priority: Priority, job: impl FnOnce() -> Option<T> + Send + 'static) {
        let mut state = self.state();
        if state.closed {
            return;
        }
        let level = priority as usize;
        state.queued[level].push_back(Box::new(move || job().map(|made| Box::new(made) as Box<dyn std::any::Any + Send>)));
        state.open[level] += 1;
        if state.workers < THREADS {
            let kept = self.clone();
            if std::thread::Builder::new()
                .name("zgx shaders ahead".into())
                .spawn(move || kept.work())
                .is_ok()
            {
                state.workers += 1;
            }
        }
        drop(state);
        self.0.more.notify_one();
    }
    fn work(self) {
        let mut state = self.state();
        loop {
            if state.closed {
                break;
            }
            let Some((level, job)) = (0..LEVELS).find_map(|level| state.queued[level].pop_front().map(|job| (level, job)))
            else {
                state = self.0.more.wait(state).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            drop(state);
            gate(|gate| gate.held == 0, |gate| gate.running += 1);
            let made = job();
            gate(|_| true, |gate| gate.running -= 1);
            state = self.state();
            if let Some(made) = made {
                state.items.push(made);
            }
            state.open[level] -= 1;
            if level == Priority::Frame as usize && state.open[level] == 0 {
                zgx::profile::mark("frame shaders compiled ahead");
            }
        }
        state.workers -= 1;
    }
    /// Stop the workers (the context is gone); what they compiled is let go
    /// with the last `Kept`.
    fn close(&self) {
        self.state().closed = true;
        self.0.more.notify_all();
    }
}

/// The context's own `Kept`: closes the queue when the context goes.
pub(crate) struct Owner(pub(crate) Kept);
impl Drop for Owner {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Start compiling the pipelines a window's first frames need: wgpu's quad
/// and blur pipelines, and the ones frames encoded with Metal directly use
/// (`metal_frame::warm`).
pub(crate) fn start(device: &wgpu::Device, quad_layout: &wgpu::PipelineLayout) -> Owner {
    let kept = Kept::default();
    crate::metal_frame::warm(device, &kept);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("quads"),
        source: wgpu::ShaderSource::Wgsl(include_str!("draw.wgsl").into()),
    });
    // As `QuadPipelines` makes them: basic and full, blended and not; the
    // blended ones first (most frames draw only with them).
    for (blend, basic, priority) in [
        (true, true, Priority::Frame),
        (true, false, Priority::Frame),
        (false, true, Priority::Later),
        (false, false, Priority::Later),
    ] {
        let (device, module, layout) = (device.clone(), module.clone(), quad_layout.clone());
        kept.spawn(priority, move || Some(crate::quad_pipeline(&device, &module, &layout, blend, None, basic)));
    }
    // A window's second frame copies from its first.
    let copies = device.clone();
    kept.spawn(Priority::Frame, move || Some(crate::copy_offset_pipeline(&copies)));
    let blur = device.clone();
    kept.spawn(Priority::Later, move || Some(crate::BlurPipelines::new(&blur)));
    Owner(kept)
}

/// Held while the host starts something no other thread may run beside:
/// jobs already running finish first and new ones wait until it's dropped
/// (`hold`). Ask holds it while Chromium starts in its process: Chromium
/// puts its allocator in then, and a worker allocating at that moment
/// crashed one first launch in a few.
pub struct Hold(());

#[derive(Default)]
struct Gate {
    held: usize,
    running: usize,
}
static GATE: Mutex<Gate> = Mutex::new(Gate { held: 0, running: 0 });
static GATE_MOVED: Condvar = Condvar::new();

/// Wait until `ready`, then `then`, under the gate's lock.
fn gate(ready: impl Fn(&Gate) -> bool, then: impl FnOnce(&mut Gate)) {
    let mut gate = GATE.lock().unwrap_or_else(|e| e.into_inner());
    while !ready(&gate) {
        gate = GATE_MOVED.wait(gate).unwrap_or_else(|e| e.into_inner());
    }
    then(&mut gate);
    drop(gate);
    GATE_MOVED.notify_all();
}

/// Pause the compiles ahead: returns once none is running.
pub fn hold() -> Hold {
    gate(|_| true, |gate| gate.held += 1);
    gate(|gate| gate.running == 0, |_| {});
    Hold(())
}

impl Drop for Hold {
    fn drop(&mut self) {
        gate(|_| true, |gate| gate.held -= 1);
||||||| d919995ea
=======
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

use std::cell::RefCell;
use std::thread::JoinHandle;

/// A thing being made on a thread of its own, taken once by whoever needs it.
pub(crate) struct Warming<T>(RefCell<Option<(&'static str, JoinHandle<T>)>>);

impl<T: Send + 'static> Warming<T> {
    /// `make` started on a thread named for `name`; nothing if no thread
    /// could be had (it is then made as it is met, as without warming).
    /// With `ZGX_PROFILE`, a mark as it is made (`profile::mark`).
    pub(crate) fn start(name: &'static str, make: impl FnOnce() -> T + Send + 'static) -> Self {
        let made = move || {
            let made = make();
            zgx::profile::mark(&format!("warm {name} made"));
            made
        };
        Self(RefCell::new(
            std::thread::Builder::new()
                .name(format!("zgx warm {name}"))
                .spawn(made)
                .ok()
                .map(|handle| (name, handle)),
        ))
    }

    /// What was made, waited for if it is still being made; `None` if it was
    /// taken already, never started, or its thread panicked. With
    /// `ZGX_PROFILE`, a frame that waits says so.
    pub(crate) fn take(&self) -> Option<T> {
        let (name, handle) = self.0.borrow_mut().take()?;
        if !handle.is_finished() {
            zgx::profile::mark(&format!("waiting for warm {name}"));
        }
        handle.join().ok()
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
        Self {
            quads,
            blur,
            #[cfg(target_os = "macos")]
            metal,
        }
>>>>>>> v0.4.1
    }
}
