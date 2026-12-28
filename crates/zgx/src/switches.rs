//! Switches for a fast path, to compare it with what it stands in for in one
//! running process (`zgx inspect switch`): a rebuild and a relaunch between
//! two measurements change more than the switch (a fresh window, a cold GPU,
//! other apps), and measured a window's frames twice apart as often as the
//! change did.
//!
//! Each is on unless switched off, and is read where its path is chosen: one
//! relaxed load with devtools built in (the `trace` feature, which `zgx
//! inspect` needs to switch one), none without, where every switch is on.
use std::sync::atomic::{AtomicBool, Ordering};

/// A fast path that can be switched off.
pub struct Switch {
    /// Its name in `zgx inspect switch`.
    pub name: &'static str,
    /// What it does, and what stands in for it while off.
    pub about: &'static str,
    on: AtomicBool,
}

impl Switch {
    const fn new(name: &'static str, about: &'static str) -> Self {
        Self {
            name,
            about,
            on: AtomicBool::new(true),
        }
    }
    /// Whether the fast path runs: always, built without the `trace`
    /// feature.
    #[inline]
    pub fn on(&self) -> bool {
        !cfg!(feature = "trace") || self.on.load(Ordering::Relaxed)
    }
    /// Run it, or not (built with the `trace` feature: without, it runs).
    pub fn set(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }
}

/// A scroll moves the pixels already drawn and paints the strip scrolled in
/// (`zgx-gpu`'s scroll copies); off, it repaints what its view shows.
pub static SCROLL_COPY: Switch = Switch::new(
    "scroll_copy",
    "scrolls copy what is drawn and paint the strip scrolled in; off, they repaint the view",
);
/// Steady frames hand over at a set point before a refresh (macOS's refresh
/// grid and its latch), and on Windows clear of the compositor's latch
/// (`frame_source::latch_wait`); off, at once, as the display link's own
/// frames do.
pub static REFRESH_GRID: Switch = Switch::new(
    "refresh_grid",
    "steady frames present at a set point before a refresh (macOS), or clear of the compositor's latch (Windows); off, as soon as drawn",
);
/// A frame paints only what changed (its damage); off, the whole window.
pub static PARTIAL_REPAINT: Switch = Switch::new(
    "partial_repaint",
    "frames paint only what changed; off, the whole window every frame",
);
/// A frame goes to the window server as it is handed over (macOS); off, when
/// the thread next waits for events.
pub static COMMIT_NOW: Switch = Switch::new(
    "commit_now",
    "a frame reaches the window server as it is handed over (macOS); off, when the main thread next rests",
);
/// The timer paces scrolls on the display's refresh grid (macOS); off, the
/// display link asks for each of their frames.
pub static SCROLL_TIMER: Switch = Switch::new(
    "scroll_timer",
    "a timer paces scrolls on the refresh grid (macOS); off, the display link does",
);
/// A scroll's frame shows its motion as of the refresh it is for (macOS); off,
/// as of when it got to start.
pub static SCROLL_DUE: Switch = Switch::new(
    "scroll_due",
    "scrolls move by refresh, however late a frame starts (macOS); off, by when it starts",
);
/// Apps hear of a scroll under way, to hold other work back
/// (`zgx_desktop::scrolling`); off, they never do.
pub static SCROLL_FIRST: Switch = Switch::new(
    "scroll_first",
    "apps hold their own work back while something scrolls (macOS); off, they are not told",
);
/// A refresh that fell due while the scroll's last frame was still being made
/// gets its frame at once (macOS); off, the next refresh does.
pub static CATCH_UP: Switch = Switch::new(
    "catch_up",
    "a scroll frame held up past its refresh starts at once (macOS); off, at the next refresh",
);
/// While something scrolls, the window's own display link says when refreshes
/// are (macOS 14 and later); off, the display's shared one does, once a second.
pub static EXACT_GRID: Switch = Switch::new(
    "exact_grid",
    "a scroll follows each refresh of its display (macOS 14+); off, a grid read once a second",
);
/// Paint over a native view too faint to see stays on the base plane, one
/// surface a frame (`NativePlacement::seen`); off, it goes on the overlay
/// plane as over any native view, two surfaces a frame.
pub static FAINT_NATIVES: Switch = Switch::new(
    "faint_natives",
    "paint over a native view too faint to see stays on the base plane; off, it takes the overlay plane",
);

/// A declared loop plays from frames drawn once (macOS's `zgx-gpu` loops.rs);
/// off, it draws a frame each tick.
pub static BAKED_LOOPS: Switch = Switch::new(
    "baked_loops",
    "small declared loops play from frames drawn once (macOS); off, they draw each tick",
);

/// A window's paint is kept, and frames after patch what changed into it
/// (`zgx-gpu`'s `render_kept`); off, each works out what it repaints anew.
pub static KEPT_FRAMES: Switch = Switch::new(
    "kept_frames",
    "a window's paint is kept and patched where it changes; off, each frame works out what it repaints anew",
);
/// It is kept where what changed lies under a backdrop filter too; off, such
/// a frame gives the kept one up and keeps none.
pub static KEPT_GLASS: Switch = Switch::new(
    "kept_glass",
    "a window's paint is kept under a backdrop blur too; off, a frame repainting under one keeps none",
);

/// A translucent node over content that overlaps paints as a group, in a
/// layer of its own (`Scene`'s `regroup`); off, each part takes the opacity
/// itself, so parts under others show through, and there is no layer. One
/// that is a group already stays one until it is opaque or invisible.
pub static OPACITY_GROUPS: Switch = Switch::new(
    "opacity_groups",
    "a translucent box over overlapping content fades as one, in a layer; off, each part fades alone, from the next fade on",
);

/// Whether declared loops play from frames drawn once (`BAKED_LOOPS`): not
/// under a virtual or frozen clock (`crate::clock`), whose time they would
/// not follow: they draw each tick, at that time.
#[doc(hidden)]
pub fn baked_loops() -> bool {
    BAKED_LOOPS.on() && !crate::clock::is_virtual()
}

/// Every switch.
pub static ALL: [&Switch; 14] = [
    &SCROLL_COPY,
    &REFRESH_GRID,
    &PARTIAL_REPAINT,
    &COMMIT_NOW,
    &SCROLL_TIMER,
    &SCROLL_DUE,
    &SCROLL_FIRST,
    &CATCH_UP,
    &EXACT_GRID,
    &FAINT_NATIVES,
    &BAKED_LOOPS,
    &KEPT_FRAMES,
    &KEPT_GLASS,
    &OPACITY_GROUPS,
];

/// The switch named `name`.
pub fn find(name: &str) -> Option<&'static Switch> {
    ALL.iter().copied().find(|s| s.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_are_on_until_switched_off_and_found_by_name() {
        let s = find("partial_repaint").expect("named");
        assert!(s.on());
        s.set(false);
        assert_eq!(PARTIAL_REPAINT.on(), !cfg!(feature = "trace"));
        s.set(true);
        assert!(find("nope").is_none());
    }
}
