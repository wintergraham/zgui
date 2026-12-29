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
#[allow(dead_code)]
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
                // Exit idle workers after 2 s so their per-thread allocator heaps
                // (used during naga/Metal shader compilation) are reclaimed; `spawn`
                // respawns workers on demand if later shaders arrive.
                let (next, timed) = self
                    .0
                    .more
                    .wait_timeout(state, std::time::Duration::from_secs(2))
                    .unwrap_or_else(|e| e.into_inner());
                state = next;
                if timed.timed_out() && state.queued.iter().all(VecDeque::is_empty) {
                    break;
                }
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

/// Whether the process is recording all MSL sources for ahead-of-time shipping
/// (`scripts/ship-shaders.py`, `ZGX_SHADER_RECORD_ALL=1`). Always false in normal runs.
pub(crate) fn recording_shaders() -> bool {
    std::env::var_os("ZGX_SHADER_RECORD_ALL").is_some_and(|v| v == "1")
        && std::env::var_os("ZGX_SHADER_RECORD").is_some_and(|dir| !dir.is_empty())
}

/// Start compiling the pipelines a window's first frames need: on macOS,
/// frames are encoded with Metal directly (`metal_frame::warm`), so we warm
/// only direct Metal pipelines and avoid pinning unused wgpu `RenderPipeline`
/// + `ShaderModule` (naga IR) duplicates in memory.
pub(crate) fn start(device: &wgpu::Device, _quad_layout: &wgpu::PipelineLayout) -> Owner {
    let kept = Kept::default();
    crate::metal_frame::warm(device, &kept);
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
    }
}
