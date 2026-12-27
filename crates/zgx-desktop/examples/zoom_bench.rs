//! What a step of a window's zoom costs the CPU: a sidebar of rows beside a
//! page of wrapping text scrolled part way (a zoom then keeps what is in view
//! in place, which lays out at once), zoomed as a browser's is. Each step's
//! phases are summed until the window rests again (instructions, and time),
//! and reported apart for scales not shown before and for scales come back to
//! (in, in, out, out, out, in, over and over). About 45 seconds.
//!
//! Run: cargo run --release -p zgx-desktop --example zoom_bench [new] [back]
//! [boxes] (steps to a new scale, 40, and back to one, 72; `boxes` draws a box
//! for each text, so what is left of a step isn't text's). Its window must
//! stay in view: a covered one draws nothing. It uses only what 0.1.3 had too,
//! so the file builds there as it is.
use std::time::Duration;
use zgx::{compose::prelude::*, profile};
use zgx_desktop::{Application, WindowOptions};

/// A step's cost: each phase's instructions and microseconds.
type Step = Vec<(&'static str, f64, f64)>;

/// Long enough for a step's frames, short of the window's rest.
const SETTLE: Duration = Duration::from_millis(350);

/// A text, or with `boxes` a box about as large.
fn words(words: String, size: f32, wrap: bool, boxes: bool) -> View {
    if boxes {
        let lines = if wrap { 2. } else { 1. };
        return div()
            .w(120.)
            .h(size * 1.3 * lines)
            .shrink_0()
            .bg(rgb(0x3a4252));
    }
    let text = text(words).text_size(size);
    if wrap { text.text_wrap(true) } else { text }
}

fn sidebar(boxes: bool) -> View {
    column()
        .w(240.)
        .h_full()
        .shrink_0()
        .p(8.)
        .gap(2.)
        .bg(rgb(0x1c2028))
        .children((0..60).map(|i| {
            row()
                .w_full()
                .h(28.)
                .shrink_0()
                .px(8.)
                .gap(8.)
                .items_center()
                .rounded(6.)
                .child(div().w(14.).h(14.).rounded(4.).bg(rgb(0x4a90e2)))
                .child(words(
                    format!("Tab {i}: a page's title, number {}", i * 37),
                    13.,
                    false,
                    boxes,
                ))
        }))
}

fn page(boxes: bool) -> View {
    column()
        .w_full()
        .p(24.)
        .gap(12.)
        .children((0..400).map(|i| {
            column()
                .w_full()
                .gap(4.)
                .child(words(format!("Section {i}"), 17., false, boxes))
                .child(words(
                    format!(
                        "Paragraph {i} says {} things in words that wrap at the page's width, \
                     {} of them over again, and ends on line {}.",
                        i * 7,
                        i * 3 + 1,
                        i * 11
                    ),
                    14.,
                    true,
                    boxes,
                ))
        }))
}

fn report(name: &str, steps: &[Step]) {
    if steps.is_empty() {
        return;
    }
    let at = |values: &mut Vec<f64>, q: f64| {
        values.sort_by(f64::total_cmp);
        values[((values.len() - 1) as f64 * q).round() as usize]
    };
    println!("{name}, {} steps:", steps.len());
    // Work alone: showing a frame and waiting for the display are neither.
    let work = |name: &str| !matches!(name, "present" | "wait");
    // (Style and text are timed within update and layout.)
    let nested = |name: &str| matches!(name, "style" | "text");
    let line = |name: &str, mut instructions: Vec<f64>, mut micros: Vec<f64>| {
        println!(
            "  {name:<8} {:>8.2}M instructions median  {:>7.2} ms median  {:>7.2} ms p95",
            at(&mut instructions, 0.5) / 1e6,
            at(&mut micros, 0.5) / 1e3,
            at(&mut micros, 0.95) / 1e3,
        );
    };
    for (phase, (name, ..)) in steps[0].iter().enumerate() {
        if work(name) && steps.iter().any(|step| step[phase].2 > 0.) {
            line(
                name,
                steps.iter().map(|step| step[phase].1).collect(),
                steps.iter().map(|step| step[phase].2).collect(),
            );
        }
    }
    let total = |step: &Step, of: fn(&(&'static str, f64, f64)) -> f64| -> f64 {
        step.iter()
            .filter(|(name, ..)| work(name) && !nested(name))
            .map(of)
            .sum()
    };
    line(
        "total",
        steps.iter().map(|step| total(step, |p| p.1)).collect(),
        steps.iter().map(|step| total(step, |p| p.2)).collect(),
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `profile::take` gives what is measured only with this set.
    // SAFETY: Nothing else runs yet.
    unsafe { std::env::set_var("ZGX_PROFILE", "1") };
    let mut args = std::env::args().skip(1);
    let new: usize = args.next().map_or(40, |v| v.parse().expect("new scales"));
    let back: usize = args.next().map_or(72, |v| v.parse().expect("steps back"));
    let boxes = args.next().is_some_and(|v| v == "boxes");
    Application::new()
        .window(WindowOptions {
            title: "zgx zoom bench".into(),
            width: 1200.,
            height: 800.,
            ..Default::default()
        })
        .run(move |cx| {
            let offset = cx.ui.signal(0_f32);
            cx.render(
                row()
                    .w_full()
                    .h_full()
                    .bg(rgb(0x14181f))
                    .text_color(rgb(0xe8e8f0))
                    .child(sidebar(boxes))
                    .child(
                        scroll(offset.clone())
                            .grow()
                            .min_w(0.)
                            .h_full()
                            .child(page(boxes)),
                    ),
            );
            let ui = cx.ui.downgrade();
            cx.tasks.spawn(async move {
                let zoom = |to: f64| {
                    if let Some(ui) = ui.upgrade() {
                        ui.set_zoom(to);
                    }
                };
                zgx::timer::sleep(Duration::from_millis(1500)).await;
                // Laid out by now, so there is this far to scroll.
                offset.set(900.);
                zoom(1.);
                zgx::timer::sleep(Duration::from_millis(1000)).await;
                let mut first: Vec<Step> = Vec::new();
                let mut again: Vec<Step> = Vec::new();
                // Zooms nothing below comes back to.
                let unseen = (0..new).map(|i| 1.013 + i as f64 * 0.017);
                // Once round first, not counted: its scales are new then.
                let round = [1.1, 1.25, 1.1, 1., 0.9, 1.];
                let seen = (0..back + round.len()).map(|i| round[i % round.len()]);
                let warm = new..new + round.len();
                for (i, to) in unseen.chain(seen).enumerate() {
                    profile::take();
                    zoom(to);
                    zgx::timer::sleep(SETTLE).await;
                    let step: Step = profile::take()
                        .into_iter()
                        .map(|(phase, instructions, time)| {
                            (phase.name(), instructions as f64, time.as_secs_f64() * 1e6)
                        })
                        .collect();
                    let drew = |name: &str| step.iter().any(|(n, _, us)| *n == name && *us > 0.);
                    if !drew("layout") || !drew("encode") {
                        println!("step {i} drew nothing: is the window in view?");
                        std::process::exit(1);
                    }
                    if warm.contains(&i) {
                        continue;
                    }
                    if i < new { &mut first } else { &mut again }.push(step);
                }
                report("to a scale not shown before", &first);
                report("back to a scale shown before", &again);
                std::process::exit(0);
            });
        })
}
