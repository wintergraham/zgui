//! macOS: whose momentum a flick scrolls by. The system's momentum events
//! move the view and lifting starts nothing; with `ZGX_SYSTEM_MOMENTUM=0`
//! lifting starts zgx's own coast and those events move nothing. Never both. Each gesture is a trackpad's tape played through a
//! window's own input path, in a process of its own (this one again, with an
//! arm to run: the switch is read once), offscreen.
#[cfg(not(target_os = "macos"))]
fn main() {}
#[cfg(target_os = "macos")]
fn main() {
    // `cargo test` lists and filters what it runs: this is one test.
    if std::env::args().any(|arg| arg == "--list") {
        return;
    }
    match std::env::var("ZGX_MOMENTUM_ARM") {
        Ok(arm) => mac::run(&arm),
        Err(_) => mac::checks(),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::time::{Duration, Instant};
    use zgx::compose::prelude::*;
    use zgx_desktop::{Application, WindowOptions};

    /// What the fingers scroll before they lift, in points: 12 scrolls at
    /// 120 Hz, 1500 points a second.
    const FINGERS: f32 = 150.;
    /// The system's momentum after them, event by event.
    const MOMENTUM: [f32; 8] = [20., 18., 15., 12., 9., 6., 3., 1.];
    /// A second touch's scroll, slow and held before it lifts.
    const TOUCH: f32 = 15.;
    const REFRESH: f32 = 8.333;

    /// The tape of `arm`, and how long it is in ms. Down is negative, as the
    /// platform has it.
    fn tape(arm: &str) -> (String, f32) {
        let mut tape = String::from("# zgx wheel tape 1\n");
        let mut at = 0.;
        let mut add = |after: f32, dy: f32, phase: &str| {
            at += after;
            tape.push_str(&format!("{at:.3} pixel 0 {} {phase}\n", -dy));
            at
        };
        add(0., 0., "started");
        for _ in 0..12 {
            add(REFRESH, FINGERS / 12., "moved");
        }
        // Held still first ("rest"), the fingers have no speed to coast by.
        let held = if arm == "rest" { 400. } else { REFRESH };
        let mut end = add(held, 0., "ended");
        let momentum: &[f32] = match arm {
            "lift" => &[],
            // Cut short by the second touch.
            "touch" => &MOMENTUM[..2],
            _ => &MOMENTUM[..],
        };
        for (i, dy) in momentum.iter().enumerate() {
            add(REFRESH, *dy, if i == 0 { "started" } else { "moved" });
        }
        if !momentum.is_empty() {
            end = add(REFRESH, 0., "ended");
        }
        if arm == "touch" {
            add(REFRESH, 0., "started");
            for _ in 0..3 {
                add(REFRESH, TOUCH / 3., "moved");
            }
            end = add(400., 0., "ended");
        }
        (tape, end)
    }

    /// Plays `arm`'s tape over a scroll view, and prints where it rests.
    pub(super) fn run(arm: &str) {
        let (tape, length) = tape(arm);
        Application::new()
            .window(WindowOptions {
                title: "Momentum".into(),
                width: 400.,
                height: 300.,
                ..Default::default()
            })
            .run(move |cx| {
                let offset = cx.ui.signal(0_f32);
                // Far longer than any of it scrolls: no edge is reached.
                cx.render(
                    scroll(offset.clone())
                        .w(400.)
                        .h(300.)
                        .child(div().h(20_000.)),
                );
                let ui = cx.ui.downgrade();
                cx.tasks.spawn(async move {
                    // The window open and drawing.
                    zgx::timer::sleep(Duration::from_millis(800)).await;
                    ui.upgrade()
                        .expect("the window's interface")
                        .wheel_tape(zgx::widgets::WheelTape::Play {
                            tape,
                            at: (200., 150.),
                        })
                        .expect("the tape plays");
                    // The tape, then any coast (0.7 s at this speed), to rest.
                    zgx::timer::sleep(Duration::from_millis(length as u64 + 1500)).await;
                    let mut rests = offset.get();
                    loop {
                        zgx::timer::sleep(Duration::from_millis(300)).await;
                        let now = offset.get();
                        if now == rests {
                            break;
                        }
                        rests = now;
                    }
                    println!("rests {rests}");
                    std::process::exit(0);
                });
            })
            .unwrap();
    }

    /// Where the view rests after `arm`, in a process by the system's momentum or zgx's.
    fn rests(arm: &str, on: bool) -> f32 {
        let side = if on { "system" } else { "zgx" };
        let out =
            std::env::temp_dir().join(format!("zgx-momentum-{}-{arm}-{side}", std::process::id()));
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .env("ZGX_MOMENTUM_ARM", arm)
            .env("ZGX_OFFSCREEN", "1")
            .env_remove("ZGX_SYSTEM_MOMENTUM")
            .stdout(std::fs::File::create(&out).unwrap());
        if !on {
            command.env("ZGX_SYSTEM_MOMENTUM", "0");
        }
        let mut child = command.spawn().unwrap();
        let start = Instant::now();
        let status = loop {
            match child.try_wait().unwrap() {
                Some(status) => break status,
                None if start.elapsed() > Duration::from_secs(60) => {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("{arm} ({side}) hangs");
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let printed = std::fs::read_to_string(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        assert!(status.success(), "{arm} ({side}): {status}, {printed:?}");
        let rests = printed
            .lines()
            .find_map(|line| line.strip_prefix("rests ")?.parse().ok())
            .unwrap_or_else(|| panic!("{arm} ({side}) printed {printed:?}"));
        println!("system_momentum: {arm} ({side}) rests at {rests}");
        rests
    }

    pub(super) fn checks() {
        let near = |got: f32, want: f32, what: &str| {
            assert!((got - want).abs() <= 1., "{what}: {got}, not {want}");
        };
        let momentum: f32 = MOMENTUM.iter().sum();

        // zgx's own coast. The curve goes 1000 (v / 4000)^(4/3) points from
        // `v`: 270 at 1500 a second.
        let lift = rests("lift", false);
        assert!(
            (200. ..340.).contains(&(lift - FINGERS)),
            "a flick coasts by itself: {lift}"
        );
        near(
            rests("rest", false),
            FINGERS,
            "the system's momentum moves nothing",
        );
        near(
            rests("flick", false),
            lift,
            "the system's momentum adds nothing to the coast",
        );
        let touch = rests("touch", false);
        assert!(
            touch >= FINGERS + TOUCH - 1. && touch < lift - 100.,
            "a finger put down stops the coast: {touch}, uninterrupted {lift}"
        );

        // The system's.
        near(rests("lift", true), FINGERS, "lifting starts no coast");
        near(
            rests("rest", true),
            FINGERS + momentum,
            "the system's momentum moves the view",
        );
        near(
            rests("flick", true),
            FINGERS + momentum,
            "a flick scrolls by the system's momentum alone",
        );
        near(
            rests("touch", true),
            FINGERS + MOMENTUM[..2].iter().sum::<f32>() + TOUCH,
            "a finger put down scrolls on from where the momentum was",
        );
    }
}
