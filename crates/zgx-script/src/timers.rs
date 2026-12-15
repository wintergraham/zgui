//! `ui.every(ms, fn)` and `ui.after(ms, fn)`: timers on zgx's own clock
//! that wake the app only when they fire (no frames between), owned like
//! `ui.effect`: by the component or builder that made them, else the script,
//! so a reload or an unmount stops them.
use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    rc::Rc,
    task::Poll,
    time::Duration,
};

type Pending = Pin<Box<dyn Future<Output = ()>>>;

/// Pause and resume for every timer of a host: a timer that comes due while
/// paused waits for the resume, which wakes it at once.
#[derive(Default)]
struct Gate {
    paused: Cell<bool>,
    /// A waker per timer waiting out the pause (`wait` polls each in turn).
    wakers: RefCell<Vec<std::task::Waker>>,
}
impl Gate {
    fn set(&self, paused: bool) {
        if paused == self.paused.replace(paused) {
            return;
        }
        if !paused {
            for waker in self.wakers.borrow_mut().drain(..) {
                waker.wake();
            }
        }
    }
    /// Resolves once unpaused (at once while unpaused already).
    fn wait(&self) -> impl Future<Output = ()> + '_ {
        std::future::poll_fn(|cx| {
            if !self.paused.get() {
                return Poll::Ready(());
            }
            self.wakers.borrow_mut().push(cx.waker().clone());
            Poll::Pending
        })
    }
}
/// Where timers run: the host view's tasks, once it mounts (a script makes
/// its timers while it loads, before that; they wait here).
#[derive(Default)]
pub(crate) struct Timers {
    tasks: RefCell<Option<zgx::compose::Tasks>>,
    pending: RefCell<Vec<Pending>>,
    /// `set_paused`'s hold on every timer: `fire`s wait it out.
    gate: Rc<Gate>,
    /// Moves on for every timer to wait its whole time again (`restart`).
    round: Rc<Round>,
}
/// How often `Timers::restart` ran, and who is waiting to hear of it.
#[derive(Default)]
struct Round {
    /// A host that restarts its timers (`Timers::keep`): no other lists them.
    on: Cell<bool>,
    number: Cell<u64>,
    /// A waker per waiting timer, which each poll adds anew.
    wakers: RefCell<Vec<std::task::Waker>>,
}
impl Round {
    /// `period` from now, or from the last `Timers::restart` since.
    async fn wait(&self, period: Duration) {
        if !self.on.get() {
            return zgx::timer::sleep(period).await;
        }
        loop {
            let from = self.number.get();
            let mut sleep = std::pin::pin!(zgx::timer::sleep(period));
            let restarted = std::future::poll_fn(|cx| {
                if self.number.get() != from {
                    return Poll::Ready(true);
                }
                if sleep.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(false);
                }
                let mut wakers = self.wakers.borrow_mut();
                if !wakers.iter().any(|w| w.will_wake(cx.waker())) {
                    wakers.push(cx.waker().clone());
                }
                Poll::Pending
            })
            .await;
            if !restarted {
                return;
            }
        }
    }
}
impl Timers {
    pub fn set_tasks(&self, tasks: zgx::compose::Tasks) {
        for task in self.pending.take() {
            tasks.spawn(task);
        }
        *self.tasks.borrow_mut() = Some(tasks);
    }
    /// Hold every timer's `fire` until resumed (`ScriptHost::pause_timers`): a
    /// host whose window is out of sight has no use for the callbacks. Waits
    /// already made wait out the pause.
    pub fn set_paused(&self, paused: bool) {
        self.gate.set(paused);
    }
    /// Keep what `restart` needs, for timers started from now on.
    pub fn keep(&self) {
        self.round.on.set(true);
    }
    /// Every timer waits its whole time again from now.
    pub fn restart(&self) {
        self.round.number.set(self.round.number.get() + 1);
        for waker in self.round.wakers.take() {
            waker.wake();
        }
    }
    pub(crate) fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        match &*self.tasks.borrow() {
            Some(tasks) => tasks.spawn(task),
            None => self.pending.borrow_mut().push(Box::pin(task)),
        }
    }
    /// Call `fire` after `period`, then every `period` while `repeat`, until
    /// the returned guard drops or `fire` says stop (returns false).
    pub fn start(
        &self,
        period: Duration,
        repeat: bool,
        mut fire: impl FnMut() -> bool + 'static,
    ) -> Stop {
        let alive = Rc::new(Cell::new(true));
        let running = alive.clone();
        let (gate, round) = (self.gate.clone(), self.round.clone());
        self.spawn(async move {
            loop {
                round.wait(period).await;
                if !running.get() {
                    return;
                }
                gate.wait().await;
                if !running.get() || !fire() || !repeat {
                    return;
                }
            }
        });
        Stop(alive)
    }
}
/// Stops its timer when dropped (or `stop`ped).
pub(crate) struct Stop(Rc<Cell<bool>>);
impl Stop {
    pub fn handle(&self) -> Rc<Cell<bool>> {
        self.0.clone()
    }
}
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
