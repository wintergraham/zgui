//! Display-paced scrolling.
//!
//! Trackpads report motion on their own clock, out of phase with the display:
//! applying each event on arrival moves content 0, 1 or 2 events' worth per
//! refresh, which reads as judder even at full frame rate. Continuous (pixel)
//! input is instead resampled: each refresh applies the motion up to one input
//! interval before the refresh, interpolated between the events around it, so
//! every frame advances evenly. Discrete wheel notches have no motion curve of
//! their own; they ease towards their destination over a few refreshes.
use std::{collections::VecDeque, time::Duration, time::Instant};

/// A pause this long ends a stroke: whatever is still buffered is applied.
const STALL: Duration = Duration::from_millis(50);
/// Refreshes keep running this long after the last input, so a gesture never
/// stops and restarts the display link (a lost refresh each time) when the
/// applied motion momentarily catches up with the input.
const LINGER: Duration = Duration::from_millis(120);
/// Bounds for the sampling delay, which tracks the input interval.
const MIN_DELAY: Duration = Duration::from_millis(4);
const MAX_DELAY: Duration = Duration::from_millis(20);
/// Wheel notches close this fraction of the remaining distance per second, in
/// the exponent: about 95% within 100 ms.
const WHEEL_RATE: f32 = 30.;

/// `ZGX_SCROLL_RESAMPLE=0` applies wheel input on arrival instead.
pub(crate) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| zgx::env::var_os("ZGX_SCROLL_RESAMPLE").is_none_or(|v| v != "0"))
}

/// When the refresh a frame is drawn for fell due: `deadline`, the refresh the
/// timer aimed at, or the last one on its grid by `now` when the main thread
/// was held up for whole refreshes. A scroll sampled at `now` instead takes a
/// late frame's lateness as motion: the content steps too far, then too little,
/// though the two frames show a refresh apart.
pub(crate) fn due(deadline: Instant, now: Instant, period: Duration) -> Instant {
    let late = now.saturating_duration_since(deadline).as_nanos();
    let refreshes = late / period.as_nanos().max(1);
    deadline + period * u32::try_from(refreshes).unwrap_or(u32::MAX / 2)
}

/// Dates continuous events by when the system sent them, not when a busy main
/// thread got to them: after a hold-up several arrive in one burst, and dated
/// by arrival they would span no time at all, so a scroll stood still for a
/// refresh and then jumped. Events sent and heard as promptly as usual keep
/// their arrival time, so an idle thread scrolls exactly as it did.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
pub(crate) struct SentTimes {
    /// How long events take to arrive when nothing holds them up, seconds.
    usual: Option<f64>,
    /// The last event's own time.
    last: f64,
}
/// An event said to be older than this was not just delivered.
#[cfg(any(target_os = "macos", test))]
const STALE: f64 = 0.5;
#[cfg(any(target_os = "macos", test))]
impl SentTimes {
    /// When an event heard at `now` (`clock`, in the seconds `sent` is in)
    /// should count as having arrived.
    pub fn arrival(&mut self, now: Instant, clock: f64, sent: f64) -> Instant {
        let lag = clock - sent;
        // Not a new event of the system's (a tape playing back finds the last
        // real one).
        if !(0. ..STALE).contains(&lag) || sent <= self.last {
            return now;
        }
        self.last = sent;
        let usual = match self.usual {
            Some(usual) if lag > usual => usual + (lag - usual) * 0.02,
            _ => lag,
        };
        self.usual = Some(usual);
        now.checked_sub(Duration::from_secs_f64(lag - usual))
            .unwrap_or(now)
    }
}

#[derive(Default)]
pub(crate) struct ScrollResampler {
    /// Arrival time and cumulative position of each buffered event.
    points: VecDeque<(Instant, (f32, f32))>,
    /// Cumulative continuous motion received and applied.
    received: (f32, f32),
    applied: (f32, f32),
    /// Smoothed spacing between continuous events.
    interval: Option<Duration>,
    /// Wheel distance not yet applied, and when it last advanced.
    wheel: (f32, f32),
    wheel_at: Option<Instant>,
    /// When the latest input arrived.
    last_input: Option<Instant>,
    /// Pointer position of the latest input; motion is delivered there.
    pub position: (f32, f32),
}

impl ScrollResampler {
    pub fn pending(&self) -> bool {
        self.received != self.applied || self.wheel != (0., 0.)
    }
    /// A gesture is under way: refreshes should keep coming at full rate.
    pub fn active(&self, now: Instant) -> bool {
        self.pending()
            || self
                .last_input
                .is_some_and(|at| now.duration_since(at) < LINGER)
    }
    /// A busy main thread can hear consecutive batches of the same touch
    /// more than STALL apart without processing a refresh in between. Send
    /// the previous batch at its own pointer position before push_precise
    /// resets the interpolation window. Leave discrete wheel easing alone.
    #[cfg(target_os = "macos")]
    pub fn drain_stalled_touch(&mut self, now: Instant) -> Option<(Instant, (f32, f32))> {
        // A wheel event can also have changed the target in the meantime.
        let last = self.points.back()?.0;
        if self.applied == self.received
            || self.last_input != Some(last)
            || self.wheel_at.is_some()
            || now.saturating_duration_since(last) < STALL
        {
            return None;
        }
        let delta = (
            self.received.0 - self.applied.0,
            self.received.1 - self.applied.1,
        );
        self.applied = self.received;
        self.points.clear();
        Some((last, delta))
    }
    /// Buffer pixel-precise motion that arrived at `now`.
    pub fn push_precise(&mut self, now: Instant, delta: (f32, f32)) {
        // Never before the event ahead of it (`SentTimes` dates events back).
        let now = self.last_input.map_or(now, |last| now.max(last));
        let last = self.last_input.replace(now);
        match last {
            Some(last) if now.duration_since(last) < STALL => {
                let gap = now.duration_since(last).max(Duration::from_micros(500));
                self.interval = Some(match self.interval {
                    Some(interval) => interval.mul_f32(0.7) + gap.mul_f32(0.3),
                    None => gap,
                });
            }
            _ => {
                // A new stroke: the first event's motion spans one interval
                // before it, not the whole idle gap.
                let delay = self.delay();
                self.points.clear();
                self.applied = self.received;
                self.points
                    .push_back((now.checked_sub(delay).unwrap_or(now), self.received));
            }
        }
        self.received.0 += delta.0;
        self.received.1 += delta.1;
        self.points.push_back((now, self.received));
    }
    /// Queue a discrete wheel step to ease in over the next refreshes.
    pub fn push_wheel(&mut self, now: Instant, delta: (f32, f32)) {
        self.last_input = Some(now);
        if self.wheel == (0., 0.) {
            self.wheel_at = Some(now);
        }
        self.wheel.0 += delta.0;
        self.wheel.1 += delta.1;
    }
    /// Deliver everything at once (no display refreshes are coming).
    pub fn flush(&mut self) -> Option<(f32, f32)> {
        let delta = (
            self.received.0 - self.applied.0 + self.wheel.0,
            self.received.1 - self.applied.1 + self.wheel.1,
        );
        self.applied = self.received;
        self.points.clear();
        self.wheel = (0., 0.);
        self.wheel_at = None;
        (delta != (0., 0.)).then_some(delta)
    }
    /// The motion to apply at a display refresh processed at `now`.
    pub fn sample(&mut self, now: Instant) -> Option<(f32, f32)> {
        let target = match self.points.back() {
            Some((last, total)) if now.duration_since(*last) >= STALL => *total,
            Some(_) => self.position_at(now.checked_sub(self.delay()).unwrap_or(now)),
            None => self.received,
        };
        // Never step back: a late sample must not undo motion already shown.
        let continuous = (
            advance(self.applied.0, target.0, self.received.0),
            advance(self.applied.1, target.1, self.received.1),
        );
        let mut delta = (continuous.0 - self.applied.0, continuous.1 - self.applied.1);
        self.applied = continuous;
        // Keep one point at or before the sample time for interpolation.
        let horizon = now.checked_sub(self.delay()).unwrap_or(now);
        while self.points.len() > 1 && self.points[1].0 <= horizon {
            self.points.pop_front();
        }
        if let Some(at) = self.wheel_at.replace(now) {
            let elapsed = now.duration_since(at).as_secs_f32();
            let share = 1. - (-WHEEL_RATE * elapsed).exp();
            for (remaining, out) in [
                (&mut self.wheel.0, &mut delta.0),
                (&mut self.wheel.1, &mut delta.1),
            ] {
                // Whole pixels: content stays on the pixel grid, and the
                // offset sums exactly even tens of thousands of pixels down,
                // where an f32 holds fractions of a pixel only roughly.
                let step = if remaining.abs() <= 1. {
                    *remaining
                } else {
                    let step = (*remaining * share).round();
                    let step = if step == 0. { remaining.signum() } else { step };
                    step.clamp(-remaining.abs(), remaining.abs())
                };
                *remaining -= step;
                *out += step;
            }
            if self.wheel == (0., 0.) {
                self.wheel_at = None;
            }
        }
        (delta != (0., 0.)).then_some(delta)
    }
    fn delay(&self) -> Duration {
        self.interval
            .unwrap_or(Duration::from_millis(8))
            .clamp(MIN_DELAY, MAX_DELAY)
    }
    /// Cumulative position at `time`, linear between the events around it.
    fn position_at(&self, time: Instant) -> (f32, f32) {
        let mut previous = match self.points.front() {
            Some((at, position)) if time <= *at => return *position,
            Some(point) => *point,
            None => return self.received,
        };
        for &(at, position) in self.points.iter().skip(1) {
            if time <= at {
                let span = at.duration_since(previous.0).as_secs_f32();
                let t = if span > 0. {
                    time.duration_since(previous.0).as_secs_f32() / span
                } else {
                    1.
                };
                return (
                    previous.1.0 + (position.0 - previous.1.0) * t,
                    previous.1.1 + (position.1 - previous.1.1) * t,
                );
            }
            previous = (at, position);
        }
        previous.1
    }
}

/// Move from `applied` towards `target` without passing `received` or
/// reversing the direction of travel.
fn advance(applied: f32, target: f32, received: f32) -> f32 {
    if received >= applied {
        target.clamp(applied, received)
    } else {
        target.clamp(received, applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MS: Duration = Duration::from_millis(1);

    /// 120 Hz input sampled by a 120 Hz display half a period out of phase:
    /// applying events on arrival alternates 0/2-event frames; resampled
    /// frames each advance by one event's worth.
    #[test]
    fn out_of_phase_input_advances_evenly() {
        let start = Instant::now();
        let mut resampler = ScrollResampler::default();
        let step = Duration::from_micros(8333);
        let mut deltas = Vec::new();
        for i in 0..60u32 {
            // Two events land in some refresh intervals and none in others.
            let jitter = if i % 3 == 0 { 3 * MS } else { Duration::ZERO };
            resampler.push_precise(start + step * i + jitter, (0., 10.));
            let refresh = start + step * i + step / 2 + 2 * MS;
            if let Some((_, dy)) = resampler.sample(refresh) {
                deltas.push(dy);
            }
        }
        let steady = &deltas[4..deltas.len() - 4];
        for dy in steady {
            assert!((dy - 10.).abs() < 4.5, "{deltas:?}");
        }
    }

    /// Frames start up to half a refresh late, each still in time for its own
    /// refresh: the content moves the same each refresh all the same. One
    /// held up past a refresh takes the motion of both.
    #[test]
    fn late_frames_advance_evenly() {
        let start = Instant::now();
        let period = Duration::from_micros(8333);
        let steps = |on_grid: bool| {
            let mut resampler = ScrollResampler::default();
            let mut steps = Vec::new();
            for i in 0..60u32 {
                resampler.push_precise(start + period * i, (0., 10.));
                let deadline = start + period * i + 2 * MS;
                let now = deadline + Duration::from_micros([0, 4000, 300, 2500][i as usize % 4]);
                let at = if on_grid { due(deadline, now, period) } else { now };
                steps.push(resampler.sample(at).unwrap_or_default().1);
            }
            steps.split_off(8)
        };
        let off = |steps: &[f32]| steps.iter().fold(0f32, |most, dy| most.max((dy - 10.).abs()));
        assert!(off(&steps(true)) < 0.5, "{:?}", steps(true));
        assert!(off(&steps(false)) > 2., "{:?}", steps(false));
        assert_eq!(due(start, start + 20 * MS, period), start + period * 2);
    }

    /// Events a held-up main thread hears all at once, after 20 ms, still
    /// spread over the time they were sent in: no refresh stands still and
    /// none takes the whole burst.
    #[test]
    fn a_burst_after_a_hold_up_keeps_its_own_times() {
        let start = Instant::now();
        let mut resampler = ScrollResampler::default();
        let mut sent = SentTimes::default();
        let mut push = |resampler: &mut ScrollResampler, event: u32, heard: u32| {
            let now = start + heard * MS;
            let at = sent.arrival(now, heard as f64 / 1e3 + 100., event as f64 / 1e3 + 100.);
            resampler.push_precise(at, (0., 10.));
        };
        for i in 0..10 {
            push(&mut resampler, i * 8, i * 8 + 1);
            resampler.sample(start + (i * 8 + 4) * MS);
        }
        for i in 10..13 {
            push(&mut resampler, i * 8, 98);
        }
        let caught_up = resampler.sample(start + 98 * MS).unwrap_or_default().1;
        let next = resampler.sample(start + 106 * MS).unwrap_or_default().1;
        assert!((15. ..35.).contains(&caught_up), "{caught_up}");
        assert!((4. ..15.).contains(&next), "{next}");
    }

    #[test]
    fn a_stalled_stroke_applies_everything() {
        let start = Instant::now();
        let mut resampler = ScrollResampler::default();
        resampler.push_precise(start, (0., 12.));
        resampler.push_precise(start + 8 * MS, (0., 12.));
        let first = resampler.sample(start + 9 * MS).unwrap_or_default().1;
        let rest = resampler.sample(start + 200 * MS).unwrap_or_default().1;
        assert!((first + rest - 24.).abs() < 1e-3);
        assert!(!resampler.pending());
    }

    // A short cancelled swipe received in batches with no refresh before
    // lift. The last two points alone would not pass the axis threshold.
    #[cfg(target_os = "macos")]
    #[test]
    fn touch_batches_across_a_stall_keep_their_motion() {
        let start = Instant::now();
        let mut motion = ScrollResampler::default();
        let mut delivered = Vec::new();
        for (ms, dx) in [(0, 0.), (1, 4.), (89, 3.), (283, 2.), (284, 0.)] {
            let at = start + ms * MS;
            if let Some((last, delta)) = motion.drain_stalled_touch(at) {
                assert_eq!(last, start + if ms == 89 { MS } else { 89 * MS });
                delivered.push(delta);
            }
            motion.push_precise(at, (dx, 0.));
        }
        delivered.extend(motion.flush());
        assert_eq!(delivered, [(4., 0.), (3., 0.), (2., 0.)]);
        assert!(!motion.pending());
    }

    #[test]
    fn wheel_notches_ease_in_and_finish() {
        let start = Instant::now();
        let mut resampler = ScrollResampler::default();
        resampler.push_wheel(start, (0., 84.));
        let mut total = 0.;
        let mut steps = Vec::new();
        for i in 1..=30u32 {
            if let Some((_, dy)) = resampler.sample(start + Duration::from_micros(8333) * i) {
                total += dy;
                steps.push(dy);
            }
        }
        assert!((total - 84.).abs() < 1e-3);
        assert!(steps[0] > steps[3], "{steps:?}");
        assert!(steps.iter().all(|step| step.fract() == 0.), "{steps:?}");
        assert!(!resampler.pending());
    }

    /// Eased notches applied far down long content land exactly on their
    /// destination, as f32 sums of fractional steps would not.
    #[test]
    fn wheel_notches_land_exactly_far_down() {
        let start = Instant::now();
        let mut resampler = ScrollResampler::default();
        let mut offset = 79_952_f32;
        for notch in 0..5u32 {
            resampler.push_wheel(start + Duration::from_millis(25) * notch, (0., 56.));
        }
        for i in 1..=60u32 {
            if let Some((_, dy)) = resampler.sample(start + Duration::from_micros(8333) * i) {
                offset += dy;
            }
        }
        assert_eq!(offset, 79_952. + 280.);
        assert!(!resampler.pending());
    }

    #[test]
    fn flush_delivers_all_buffered_motion() {
        let start = Instant::now();
        let mut resampler = ScrollResampler::default();
        resampler.push_precise(start, (3., 5.));
        resampler.push_wheel(start, (0., 28.));
        assert_eq!(resampler.flush(), Some((3., 33.)));
        assert!(!resampler.pending());
    }
}
