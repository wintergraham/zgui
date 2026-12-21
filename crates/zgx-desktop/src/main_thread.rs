//! Sharing the main thread with an app's other work on it (a browser
//! engine's message pump): when the next frame the person is waiting on is
//! due ([`frame_due`]), so long work starts after it rather than over it, and
//! when that work is due ([`work_due`]), so a wait for the display's refresh
//! gives it the thread instead.
use std::{
    sync::{
        Condvar, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// An instant any thread reads and writes without a lock: nanoseconds since
/// the first use, 0 for none.
struct Moment(AtomicU64);
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
impl Moment {
    fn set(&self, at: Option<Instant>) {
        let since = |at: Instant| at.saturating_duration_since(*EPOCH).as_nanos() as u64;
        self.0
            .store(at.map_or(0, |at| since(at).max(1)), Ordering::SeqCst);
    }
    fn get(&self) -> Option<Instant> {
        match self.0.load(Ordering::SeqCst) {
            0 => None,
            since => Some(*EPOCH + Duration::from_nanos(since)),
        }
    }
}

static FRAME: Moment = Moment(AtomicU64::new(0));
static WORK: Moment = Moment(AtomicU64::new(0));

/// When the next frame answering input is due (a scroll's, a drag's, what a
/// press just set moving); in the past, one is waiting for the main thread
/// now. `None` while nothing the person does is moving a window, and
/// everywhere but macOS.
pub fn frame_due() -> Option<Instant> {
    FRAME.get()
}
/// What [`frame_due`] says from here on.
#[cfg(target_os = "macos")]
pub(crate) fn set_frame_due(at: Option<Instant>) {
    FRAME.set(at);
}
static DRAWING: AtomicBool = AtomicBool::new(false);
/// Whether the main thread is drawing a window's frame now (layout, paint,
/// submit). Read from other threads by a host's profiler, which uses it to
/// tell the interface's own drawing from the rest of the main thread's work.
pub fn drawing() -> bool {
    DRAWING.load(Ordering::Relaxed)
}
/// What [`drawing`] says from here on; returns what it said before.
pub(crate) fn set_drawing(on: bool) -> bool {
    DRAWING.swap(on, Ordering::Relaxed)
}
static HEADLESS_DRAW: AtomicBool = AtomicBool::new(false);
/// Stops every window drawing from here on (`true`): no layout, no paint, no
/// present. For a process whose windows hold only native views another
/// process shows (a browser engine whose interface runs elsewhere): its
/// scripts and native views keep working, its frames cost nothing.
pub fn set_draw_disabled(off: bool) {
    HEADLESS_DRAW.store(off, Ordering::Relaxed);
}
pub(crate) fn draw_disabled() -> bool {
    HEADLESS_DRAW.load(Ordering::Relaxed)
}
static HELD: Moment = Moment(AtomicU64::new(0));
/// Holds every window's next frame until `until` (`None`: draws again now).
/// For a host whose values come from another process: the frame after an
/// input waits for that process's answer, briefly, so both show together.
pub fn hold_frames(until: Option<Instant>) {
    HELD.set(until);
}
/// Whether frames are held now ([`hold_frames`]).
pub(crate) fn frames_held() -> bool {
    HELD.get().is_some_and(|until| Instant::now() < until)
}
static SCROLLING: AtomicBool = AtomicBool::new(false);
/// Whether a window is scrolling (a trackpad, a wheel, a fling), from its first
/// event until it has come to rest: every refresh then has something new to
/// show. Always `false` off macOS.
pub fn scrolling() -> bool {
    SCROLLING.load(Ordering::SeqCst) && zgx::switches::SCROLL_FIRST.on()
}
/// What [`scrolling`] says from here on.
#[cfg(target_os = "macos")]
pub(crate) fn set_scrolling(on: bool) {
    SCROLLING.store(on, Ordering::SeqCst);
}
/// The display link asked for a frame: one that was coming is due now. On
/// the link's thread.
#[cfg(target_os = "macos")]
pub(crate) fn frame_asked() {
    let now = EPOCH.elapsed().as_nanos() as u64;
    // Not over a `None` the main thread says meanwhile.
    let _ = FRAME
        .0
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |at| {
            (at != 0).then_some(now.max(1))
        });
}

static LOCK: Mutex<()> = Mutex::new(());
static CHANGED: Condvar = Condvar::new();
static RESTING: AtomicBool = AtomicBool::new(false);

/// Says when the app next has work for the main thread, `None` for none.
/// From any thread. A frame waiting for its point in a refresh is handed
/// over early when work falls due meanwhile: the wait sleeps on the main
/// thread, most of a refresh for each frame of a steady animation.
pub fn work_due(at: Option<Instant>) {
    WORK.set(at);
    if at.is_some() && RESTING.load(Ordering::SeqCst) {
        let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        CHANGED.notify_one();
    }
}
/// Sleeps the main thread until `until`, or until work is due on it
/// ([`work_due`]): `true` if that came first.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn rest(until: Instant) -> bool {
    /// A long sleep ends up to a millisecond or two late (the kernel
    /// coalesces timers in proportion to their length), so the last stretch
    /// is a short one of its own.
    const SHORT: Duration = Duration::from_micros(1500);
    let mut lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    RESTING.store(true, Ordering::SeqCst);
    let cut = loop {
        // Read after `RESTING` is set and under the lock: work said to be
        // due from here on finds this resting and wakes it.
        let work = WORK.get();
        let now = Instant::now();
        if now >= until {
            break false;
        }
        if work.is_some_and(|at| at <= now) {
            break true;
        }
        let left = work.map_or(until, |at| at.min(until)) - now;
        let nap = match left > SHORT {
            true => left - SHORT,
            false => left,
        };
        lock = CHANGED
            .wait_timeout(lock, nap)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    };
    RESTING.store(false, Ordering::SeqCst);
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rest_ends_for_work_and_otherwise_lasts() {
        let ms = Duration::from_millis;
        let start = Instant::now();
        assert!(!rest(start + ms(20)));
        assert!(start.elapsed() >= ms(20));
        // Due already, due meanwhile, and said to be due from another thread.
        work_due(Some(Instant::now()));
        assert!(rest(Instant::now() + ms(5000)));
        work_due(Some(Instant::now() + ms(10)));
        assert!(rest(Instant::now() + ms(5000)));
        work_due(None);
        let other = std::thread::spawn(move || {
            std::thread::sleep(ms(10));
            work_due(Some(Instant::now()));
        });
        assert!(rest(Instant::now() + ms(5000)));
        other.join().unwrap();
        work_due(None);
    }
}
