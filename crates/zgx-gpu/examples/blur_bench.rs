//! Offscreen benchmark and visual capture for backdrop blurs across layouts.
//!
//! Run:
//!   cargo run --release -p zgx-gpu --example blur_bench -- [--only NAME] [--frames N] [--reps R] [--dump DIR] [--dump-raw DIR] [--wgpu]
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use zgx::scene::*;
use zgx_gpu::GpuRenderer;

const W: f32 = 1280.;
const H: f32 = 800.;

struct Case {
    name: &'static str,
    width: f32,
    height: f32,
    scale: f32,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    TopHeaderScroll,
    BottomBar,
    LeftSidebar,
    RightSidebar,
    AllSidesPanel,
    RoundedPanel,
    TinyNode,
    FullWindowShortRamp,
    FullWindowLongRamp,
    ShortRampBand,
    LongRampBand,
    MultiBlur,
    OutsideDamage,
    UniformPanel,
}

const CASES: &[Case] = &[
    Case {
        name: "top_header_scroll",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::TopHeaderScroll,
    },
    Case {
        name: "bottom_bar",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::BottomBar,
    },
    Case {
        name: "left_sidebar",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::LeftSidebar,
    },
    Case {
        name: "right_sidebar",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::RightSidebar,
    },
    Case {
        name: "all_sides_panel",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::AllSidesPanel,
    },
    Case {
        name: "rounded_panel",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::RoundedPanel,
    },
    Case {
        name: "tiny_node",
        width: 200.,
        height: 120.,
        scale: 2.,
        kind: Kind::TinyNode,
    },
    Case {
        name: "full_window_short",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::FullWindowShortRamp,
    },
    Case {
        name: "full_window_long",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::FullWindowLongRamp,
    },
    Case {
        name: "scale_1_header",
        width: W,
        height: H,
        scale: 1.,
        kind: Kind::TopHeaderScroll,
    },
    Case {
        name: "short_ramp_band",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::ShortRampBand,
    },
    Case {
        name: "long_ramp_band",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::LongRampBand,
    },
    Case {
        name: "multi_blur",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::MultiBlur,
    },
    Case {
        name: "outside_damage",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::OutsideDamage,
    },
    Case {
        name: "uniform_panel",
        width: W,
        height: H,
        scale: 2.,
        kind: Kind::UniformPanel,
    },
];

fn fixed(width: f32, height: f32) -> Style {
    Style {
        width: Some(width),
        height: Some(height),
        ..Default::default()
    }
}

/// Rich high-contrast scrolling backdrop: stripes, cards, thin hairlines and
/// text so any banding, seam, wrong ramp direction or edge bleed is obvious.
fn build_backdrop(scene: &mut Scene, w: f32, h: f32) -> (NodeId, NodeId) {
    let root = scene.root();
    scene.set_kind(root, NodeKind::Container(Layout::Overlay));
    scene.append(root, NodeKind::Rect(Color(14, 17, 24, 255)), fixed(w, h));
    let content = scene.append(
        root,
        NodeKind::Container(Layout::Overlay),
        fixed(w, h + 400.),
    );
    let palette = [
        Color(235, 87, 87, 255),
        Color(242, 153, 74, 255),
        Color(242, 201, 76, 255),
        Color(39, 174, 96, 255),
        Color(47, 128, 237, 255),
        Color(155, 81, 224, 255),
        Color(86, 204, 242, 255),
    ];
    if w <= 240. {
        // Fine high-contrast stripes for tiny-node test.
        for i in 0..20 {
            let color = if i % 2 == 0 {
                Color(250, 250, 255, 255)
            } else {
                palette[i % palette.len()]
            };
            let stripe = scene.append(content, NodeKind::Rect(color), fixed(10., h + 60.));
            scene.set_transform(
                stripe,
                Transform {
                    x: i as f32 * 10.,
                    y: 0.,
                },
            );
        }
        let pill = scene.append(
            content,
            NodeKind::Rect(Color(255, 220, 60, 255)),
            fixed(12., 12.),
        );
        scene.set_transform(pill, Transform { x: 8., y: 8. });
        return (content, pill);
    }
    // Vertical colour columns across the width so horizontal ramps (sidebars)
    // and vertical ramps (headers/bars) both cross sharp edges.
    let cols = 16;
    let col_w = w / cols as f32;
    for c in 0..cols {
        let bar = scene.append(
            content,
            NodeKind::Rect(palette[c % palette.len()]),
            fixed((col_w * 0.45).max(8.), h + 400.),
        );
        scene.set_transform(
            bar,
            Transform {
                x: c as f32 * col_w + 8.,
                y: 0.,
            },
        );
    }
    // Horizontal cards, hairlines and crisp text rows.
    for r in 0..24 {
        let y = r as f32 * 48. + 6.;
        let card = scene.append(
            content,
            NodeKind::Quad(QuadStyle {
                fill: if r % 2 == 0 {
                    Color(26, 32, 46, 235)
                } else {
                    Color(38, 46, 64, 235)
                },
                radius: 10.,
                border_color: Color(230, 240, 255, 110),
                border_width: 1.,
                ..Default::default()
            }),
            fixed(w - 48., 38.),
        );
        scene.set_transform(card, Transform { x: 24., y });
        let chip = scene.append(
            content,
            NodeKind::Quad(QuadStyle {
                fill: palette[r % palette.len()],
                radius: 6.,
                ..Default::default()
            }),
            fixed(22., 22.),
        );
        scene.set_transform(chip, Transform { x: 36., y: y + 8. });
        let label = scene.append(
            content,
            NodeKind::Text {
                text: format!(
                    "Row {r:02} — Quick brown fox jumps over 1234567890 sharp glyphs & crisp edges"
                )
                .into(),
                font_size: 16.,
                color: Color(245, 248, 255, 255),
            },
            fixed(w - 110., 24.),
        );
        scene.set_transform(label, Transform { x: 72., y: y + 9. });
    }
    // Small indicator near y=600 (outside an 80px top header) for outside_damage.
    let dot = scene.append(
        root,
        NodeKind::Quad(QuadStyle {
            fill: Color(80, 220, 140, 255),
            radius: 6.,
            ..Default::default()
        }),
        fixed(24., 24.),
    );
    scene.set_transform(
        dot,
        Transform {
            x: w - 60.,
            y: 600.,
        },
    );
    (content, dot)
}

/// Add each layout's backdrop blur node(s).
fn add_blur(scene: &mut Scene, w: f32, h: f32, kind: Kind) {
    let root = scene.root();
    match kind {
        Kind::TopHeaderScroll => {
            let bar = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(w, 80.));
            scene.set_effects(
                bar,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(bar, BlurFade::from_top());
        }
        Kind::BottomBar => {
            let bar = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(w, 96.));
            scene.set_transform(bar, Transform { x: 0., y: h - 96. });
            scene.set_effects(
                bar,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(bar, BlurFade::from_bottom());
        }
        Kind::LeftSidebar => {
            let bar = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(240., h));
            scene.set_effects(
                bar,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(bar, BlurFade::from_left());
        }
        Kind::RightSidebar => {
            let bar = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(240., h));
            scene.set_transform(bar, Transform { x: w - 240., y: 0. });
            scene.set_effects(
                bar,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(bar, BlurFade::from_right());
        }
        Kind::AllSidesPanel => {
            let panel = scene.append(
                root,
                NodeKind::Rect(Color(18, 22, 34, 48)),
                fixed(600., 400.),
            );
            scene.set_transform(panel, Transform { x: 340., y: 200. });
            scene.set_effects(
                panel,
                Effects {
                    blur_radius: 16.,
                    edge_fade: 48.,
                    ..Default::default()
                },
            );
        }
        Kind::RoundedPanel => {
            let panel = scene.append(
                root,
                NodeKind::Quad(QuadStyle {
                    fill: Color(18, 22, 34, 48),
                    radius: 28.,
                    border_color: Color(255, 255, 255, 90),
                    border_width: 1.,
                    ..Default::default()
                }),
                fixed(480., 300.),
            );
            scene.set_transform(panel, Transform { x: 400., y: 250. });
            scene.set_effects(
                panel,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(panel, BlurFade::from_top().start(40.).to(260.));
        }
        Kind::TinyNode => {
            let node = scene.append(root, NodeKind::Rect(Color(18, 22, 34, 40)), fixed(40., 24.));
            scene.set_transform(node, Transform { x: 80., y: 48. });
            scene.set_effects(
                node,
                Effects {
                    blur_radius: 16.,
                    edge_fade: 40.,
                    ..Default::default()
                },
            );
        }
        Kind::FullWindowShortRamp => {
            let overlay = scene.append(root, NodeKind::Rect(Color(0, 0, 0, 0)), fixed(w, h));
            scene.set_effects(
                overlay,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(overlay, BlurFade::from_top().to(80.));
        }
        Kind::FullWindowLongRamp => {
            let overlay = scene.append(root, NodeKind::Rect(Color(0, 0, 0, 0)), fixed(w, h));
            scene.set_effects(
                overlay,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(overlay, BlurFade::from_top().to(400.));
        }
        Kind::ShortRampBand => {
            let band = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(w, 320.));
            scene.set_effects(
                band,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(band, BlurFade::from_top().start(288.).to(320.));
        }
        Kind::LongRampBand => {
            let band = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(w, 320.));
            scene.set_effects(
                band,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(band, BlurFade::from_top().start(40.).to(320.));
        }
        Kind::MultiBlur => {
            let top = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(w, 80.));
            scene.set_effects(
                top,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(top, BlurFade::from_top());

            let bottom = scene.append(root, NodeKind::Rect(Color(16, 20, 30, 36)), fixed(w, 96.));
            scene.set_transform(bottom, Transform { x: 0., y: h - 96. });
            scene.set_effects(
                bottom,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(bottom, BlurFade::from_bottom());

            let left = scene.append(
                root,
                NodeKind::Rect(Color(16, 20, 30, 36)),
                fixed(220., h - 176.),
            );
            scene.set_transform(left, Transform { x: 0., y: 80. });
            scene.set_effects(
                left,
                Effects {
                    blur_radius: 14.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(left, BlurFade::from_left().start(40.).to(220.));

            for (x, y) in [(320., 220.), (740., 360.)] {
                let card = scene.append(
                    root,
                    NodeKind::Quad(QuadStyle {
                        fill: Color(24, 30, 44, 60),
                        radius: 20.,
                        border_color: Color(255, 255, 255, 80),
                        border_width: 1.,
                        ..Default::default()
                    }),
                    fixed(300., 160.),
                );
                scene.set_transform(card, Transform { x, y });
                scene.set_effects(
                    card,
                    Effects {
                        blur_radius: 14.,
                        edge_fade: 36.,
                        ..Default::default()
                    },
                );
            }
        }
        Kind::OutsideDamage => {
            let overlay = scene.append(root, NodeKind::Rect(Color(0, 0, 0, 0)), fixed(w, h));
            scene.set_effects(
                overlay,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
            scene.set_blur_fade(overlay, BlurFade::from_top().to(80.));
        }
        Kind::UniformPanel => {
            let panel = scene.append(
                root,
                NodeKind::Quad(QuadStyle {
                    fill: Color(18, 22, 34, 48),
                    radius: 16.,
                    ..Default::default()
                }),
                fixed(600., 400.),
            );
            scene.set_transform(panel, Transform { x: 340., y: 200. });
            scene.set_effects(
                panel,
                Effects {
                    blur_radius: 16.,
                    ..Default::default()
                },
            );
        }
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut only: Option<String> = None;
    let mut frames: usize = 20;
    let mut reps: usize = 5;
    let mut warmup: usize = 12;
    let mut dump: Option<PathBuf> = None;
    let mut dump_raw: Option<PathBuf> = None;
    let mut check_raw: Option<PathBuf> = None;
    let mut wgpu_mode = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--only" => only = args.next(),
            "--frames" => frames = args.next().expect("frames").parse()?,
            "--reps" => reps = args.next().expect("reps").parse()?,
            "--warmup" => warmup = args.next().expect("warmup").parse()?,
            "--dump" => dump = args.next().map(PathBuf::from),
            "--dump-raw" => dump_raw = args.next().map(PathBuf::from),
            "--check-raw" => check_raw = args.next().map(PathBuf::from),
            "--wgpu" => wgpu_mode = true,
            other => return Err(format!("unknown arg: {other}").into()),
        }
    }
    if let Some(dir) = &dump {
        std::fs::create_dir_all(dir)?;
    }
    if let Some(dir) = &dump_raw {
        std::fs::create_dir_all(dir)?;
    }
    println!(
        "{:<20} {:>6} {:>6} {:>7} {:>7} {:>8} {:>9} {:>10} {:>10} {:>5} {:>5} {:>5}",
        "layout",
        "scale",
        "gpu_lo",
        "gpu_med",
        "gpu_hi",
        "spread",
        "cpu_us",
        "texels",
        "out_px",
        "pass",
        "slots",
        "draws"
    );
    for case in CASES {
        if let Some(filter) = &only
            && !case.name.contains(filter.as_str())
        {
            continue;
        }
        let pw = (case.width * case.scale).round() as u32;
        let ph = (case.height * case.scale).round() as u32;
        let mut gpu = GpuRenderer::new(pw, ph)?;
        gpu.set_scale_factor(case.scale);
        gpu.set_direct_metal(!wgpu_mode);
        let mut scene = Scene::new(case.width, case.height);
        let (content, dot) = build_backdrop(&mut scene, case.width, case.height);
        add_blur(&mut scene, case.width, case.height, case.kind);
        let d = scene.flush().damage;
        gpu.render(&scene, &d)?;
        let px = gpu.readback()?;
        if let Some(dir) = &dump {
            image::save_buffer(
                dir.join(format!("{}.png", case.name)),
                &px,
                pw,
                ph,
                image::ColorType::Rgba8,
            )?;
        }
        if let Some(dir) = &dump_raw {
            std::fs::write(dir.join(format!("{}.rgba", case.name)), &px)?;
        }
        if let Some(dir) = &check_raw {
            let ref_path = dir.join(format!("{}.rgba", case.name));
            if let Ok(expected) = std::fs::read(&ref_path) {
                let max_diff = expected
                    .iter()
                    .zip(&px)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                let changed = expected
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(px.as_chunks::<4>().0)
                    .filter(|(a, b)| a != b)
                    .count();
                eprintln!(
                    "diff {:<20}: max_channel_diff={} changed_pixels={}",
                    case.name, max_diff, changed
                );
            }
        }

        // Warm-up frames (extra on first case to wake virtual GPU clocks).
        let warm = if case.name == "top_header_scroll" {
            warmup.max(24)
        } else {
            warmup
        };
        for f in 0..warm {
            step(&mut scene, content, dot, case.kind, f);
            let d = scene.flush().damage;
            gpu.render(&scene, &d)?;
            gpu.debug_finish();
            #[cfg(target_os = "macos")]
            let _ = gpu.take_gpu_time();
        }

        // Measure `reps` independent batches of `frames` frames each.
        let mut rep_gpu_ms = Vec::with_capacity(reps);
        let mut rep_cpu_us = Vec::with_capacity(reps);
        let mut last_stats = zgx_gpu::GpuStats::default();
        for rep in 0..reps {
            let mut gpu_total = 0.0_f64;
            let mut gpu_count = 0usize;
            let mut cpu_total = Duration::ZERO;
            for f in 0..frames {
                step(&mut scene, content, dot, case.kind, rep * frames + f + 10);
                let t0 = Instant::now();
                let d = scene.flush().damage;
                let stats = gpu.render(&scene, &d)?;
                cpu_total += t0.elapsed();
                last_stats = stats;
                // Wait for GPU completion and harvest Metal GPU time.
                gpu.debug_finish();
                #[cfg(target_os = "macos")]
                let time = gpu.take_gpu_time();
                #[cfg(not(target_os = "macos"))]
                let time: Option<Duration> = None;
                if let Some(g) = time {
                    gpu_total += ms(g);
                    gpu_count += 1;
                }
            }
            if gpu_count > 0 {
                rep_gpu_ms.push(gpu_total / gpu_count as f64);
            }
            rep_cpu_us.push(cpu_total.as_secs_f64() * 1e6 / frames as f64);
        }
        rep_gpu_ms.sort_by(|a, b| a.total_cmp(b));
        rep_cpu_us.sort_by(|a, b| a.total_cmp(b));
        let (gpu_lo, gpu_med, gpu_hi, spread) = if !rep_gpu_ms.is_empty() {
            let lo = rep_gpu_ms[0];
            let med = rep_gpu_ms[rep_gpu_ms.len() / 2];
            let hi = *rep_gpu_ms.last().unwrap();
            let sp = if lo > 0. { (hi - lo) / lo * 100. } else { 0. };
            (lo, med, hi, sp)
        } else {
            (f64::NAN, f64::NAN, f64::NAN, f64::NAN)
        };
        let cpu_med = rep_cpu_us[rep_cpu_us.len() / 2];
        println!(
            "{:<20} {:>5.0}x {:>6.3} {:>7.3} {:>7.3} {:>7.1}% {:>9.1} {:>10} {:>10} {:>5} {:>5} {:>5}",
            case.name,
            case.scale,
            gpu_lo,
            gpu_med,
            gpu_hi,
            spread,
            cpu_med,
            last_stats.blur_texels,
            last_stats.blur_output_pixels,
            last_stats.blur_passes,
            last_stats.blur_slots,
            last_stats.draw_calls,
        );
    }
    Ok(())
}

fn step(scene: &mut Scene, content: NodeId, dot: NodeId, kind: Kind, frame: usize) {
    match kind {
        Kind::OutsideDamage => {
            let x = if frame.is_multiple_of(2) {
                1220.
            } else {
                1200.
            };
            scene.set_transform(dot, Transform { x, y: 600. });
        }
        _ => {
            let offset = -((frame % 40) as f32 * 3.0);
            scene.set_transform(content, Transform { x: 0., y: offset });
        }
    }
}
