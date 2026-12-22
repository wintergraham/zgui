//! Directional and per-side progressive backdrop blur pixel tests on both
//! direct Metal and wgpu paths, plus backward-compatibility checks against the
//! existing all-sides and uniform blur behaviour.
use zgx::scene::*;
use zgx_gpu::GpuRenderer;

fn gpu_fixture() -> std::sync::MutexGuard<'static, ()> {
    static DEVICE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
    DEVICE_TEST
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fixed(w: f32, h: f32) -> Style {
    Style {
        width: Some(w),
        height: Some(h),
        ..Default::default()
    }
}

/// High-contrast vertical black/white split across the middle (`x = w/2`) or
/// horizontal split (`y = h/2`), so blur strength at any position along the
/// ramp is directly readable from how far the boundary spreads.
fn split_scene(w: f32, h: f32, vertical_split: bool, fade: BlurFade, radius: f32) -> Scene {
    let mut s = Scene::new(w, h);
    s.set_kind(s.root(), NodeKind::Container(Layout::Overlay));
    s.append(s.root(), NodeKind::Rect(Color(0, 0, 0, 255)), fixed(w, h));
    if vertical_split {
        s.append(
            s.root(),
            NodeKind::Rect(Color(255, 255, 255, 255)),
            fixed(w / 2., h),
        );
    } else {
        s.append(
            s.root(),
            NodeKind::Rect(Color(255, 255, 255, 255)),
            fixed(w, h / 2.),
        );
    }
    let glass = s.append(s.root(), NodeKind::Rect(Color(0, 0, 0, 0)), fixed(w, h));
    s.set_effects(
        glass,
        Effects {
            blur_radius: radius,
            ..Default::default()
        },
    );
    s.set_blur_fade(glass, fade);
    s
}

fn render_pixels(w: u32, h: u32, scale: f32, direct: bool, scene: &mut Scene) -> Vec<u8> {
    let mut gpu = GpuRenderer::new(w, h).unwrap();
    gpu.set_scale_factor(scale);
    gpu.set_direct_metal(direct);
    let d = scene.flush().damage;
    gpu.render(scene, &d).unwrap();
    gpu.readback().unwrap()
}

/// Exact 1D Gaussian blur of a step edge (255 for `i < mid`, 0 for `i >= mid`)
/// with mirrored edges at `[0, len)`.
fn exact_step_gaussian(len: i64, mid: i64, at: i64, sigma: f64) -> f64 {
    if sigma <= 1e-6 {
        return if at < mid { 255. } else { 0. };
    }
    let mirror = |x: i64| {
        let m = if x < 0 { -1 - x } else { x };
        (if m >= len { 2 * len - 1 - m } else { m }).clamp(0, len - 1)
    };
    let r = (3.5 * sigma).ceil() as i64;
    let (mut sum, mut weight) = (0., 0.);
    for i in -r..=r {
        let w = (-(i * i) as f64 / (2. * sigma * sigma)).exp();
        let v = if mirror(at + i) < mid { 255. } else { 0. };
        sum += v * w;
        weight += w;
    }
    sum / weight
}

#[test]
fn directional_ramps_match_direction_and_direct_vs_wgpu() {
    let _gpu_fixture = gpu_fixture();
    // Top -> bottom: full blur at top, sharp at bottom.
    for direct in [true, false] {
        let mut top = split_scene(160., 160., true, BlurFade::from_top(), 12.);
        let px = render_pixels(160, 160, 1., direct, &mut top);
        let at = |x: usize, y: usize| px[(y * 160 + x) * 4];
        // Just right of the x=80 boundary (at x=86): heavily blurred near top,
        // monotonically decreasing to 0 (sharp black) at bottom.
        assert!(
            at(86, 4) > 50,
            "top edge blurred, direct={direct}: {}",
            at(86, 4)
        );
        assert!(at(86, 80) < at(86, 4), "middle less blurred than top");
        assert!(at(86, 158) <= 2, "bottom edge sharp: {}", at(86, 158));

        // Bottom -> top: exact vertical mirror of top -> bottom.
        let mut bottom = split_scene(160., 160., true, BlurFade::from_bottom(), 12.);
        let pb = render_pixels(160, 160, 1., direct, &mut bottom);
        let atb = |x: usize, y: usize| pb[(y * 160 + x) * 4];
        assert!(atb(86, 156) > 50, "bottom edge blurred: {}", atb(86, 156));
        assert!(atb(86, 2) <= 2, "top edge sharp: {}", atb(86, 2));
        assert!(
            at(86, 10).abs_diff(atb(86, 149)) <= 2,
            "top/bottom symmetric: {} vs {}",
            at(86, 10),
            atb(86, 149)
        );

        // Left -> right (horizontal black/white split at y=80).
        let mut left = split_scene(160., 160., false, BlurFade::from_left(), 12.);
        let pl = render_pixels(160, 160, 1., direct, &mut left);
        let atl = |x: usize, y: usize| pl[(y * 160 + x) * 4];
        assert!(atl(4, 86) > 50, "left edge blurred: {}", atl(4, 86));
        assert!(atl(158, 86) <= 2, "right edge sharp: {}", atl(158, 86));

        // Right -> left.
        let mut right = split_scene(160., 160., false, BlurFade::from_right(), 12.);
        let pr = render_pixels(160, 160, 1., direct, &mut right);
        let atr = |x: usize, y: usize| pr[(y * 160 + x) * 4];
        assert!(atr(156, 86) > 50, "right edge blurred: {}", atr(156, 86));
        assert!(atr(2, 86) <= 2, "left edge sharp: {}", atr(2, 86));
    }
    // Direct Metal and wgpu produce identical pixels (within 1/255 rounding).
    let mut a = split_scene(
        160.,
        160.,
        true,
        BlurFade::from_top().start(20.).to(120.),
        12.,
    );
    let mut b = split_scene(
        160.,
        160.,
        true,
        BlurFade::from_top().start(20.).to(120.),
        12.,
    );
    let direct_px = render_pixels(320, 320, 2., true, &mut a);
    let wgpu_px = render_pixels(320, 320, 2., false, &mut b);
    let max_diff = direct_px
        .iter()
        .zip(&wgpu_px)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(max_diff <= 1, "direct Metal vs wgpu max diff {max_diff}");
}

#[test]
fn directional_partial_ramp_leaves_past_end_untouched_and_matches_gaussian() {
    let _gpu_fixture = gpu_fixture();
    let mut s = split_scene(
        256.,
        256.,
        true,
        BlurFade::from_top().start(32.).to(160.),
        16.,
    );
    let px = render_pixels(256, 256, 1., true, &mut s);
    let at = |x: usize, y: usize| px[(y * 256 + x) * 4];
    // Hold region [0..32]: full Gaussian blur (sigma = 16).
    let worst_full = (0..256_i64)
        .map(|x| (at(x as usize, 16) as f64 - exact_step_gaussian(256, 128, x, 16.)).abs())
        .fold(0_f64, f64::max);
    assert!(
        worst_full <= 3.,
        "full-blur plateau matches Gaussian, worst={worst_full:.2}"
    );
    // Mid-ramp octave points (sigma = 8, 4, 2) match exact Gaussian reference too.
    for (label, target_sigma) in [("sigma=8", 8.0_f64), ("sigma=4", 4.0), ("sigma=2", 2.0)] {
        let t = (target_sigma / 16.0).sqrt();
        let y = (160.0 - 128.0 * t).round() as usize;
        let actual_t = ((160.0 - (y as f64 + 0.5)) / 128.0).clamp(0., 1.);
        let sigma_y = 16.0 * actual_t * actual_t;
        let worst = (0..256_i64)
            .map(|x| (at(x as usize, y) as f64 - exact_step_gaussian(256, 128, x, sigma_y)).abs())
            .fold(0_f64, f64::max);
        assert!(
            worst <= 3.5,
            "mid-ramp {label} (y={y}, sigma={sigma_y:.2}) matches Gaussian, worst={worst:.2}"
        );
    }
    // Past `to` (y >= 160): strictly sharp, zero blur bleed.
    for y in [162, 200, 250] {
        assert_eq!(at(127, y), 255, "sharp white left of split at y={y}");
        assert_eq!(at(128, y), 0, "sharp black right of split at y={y}");
    }
    // Smooth monotonic transition across the ramp at x = 134 (no jumps/seams).
    let ramp: Vec<u8> = (32..=160).map(|y| at(134, y)).collect();
    assert!(ramp.first().unwrap() > &80 && ramp.last().unwrap() == &0);
    for w in ramp.windows(2) {
        assert!(
            w[0] + 1 >= w[1] && w[0].abs_diff(w[1]) <= 6,
            "smooth ramp without banding/seams: {} -> {}",
            w[0],
            w[1]
        );
    }
}

#[test]
fn legacy_all_sides_and_uniform_blur_stay_identical() {
    let _gpu_fixture = gpu_fixture();
    // Legacy `edge_fade` matches `BlurFade::all` identically on a transparent blur node.
    let mut legacy = Scene::new(200., 200.);
    legacy.set_kind(legacy.root(), NodeKind::Container(Layout::Overlay));
    legacy.append(
        legacy.root(),
        NodeKind::Rect(Color(0, 0, 0, 255)),
        fixed(200., 200.),
    );
    legacy.append(
        legacy.root(),
        NodeKind::Rect(Color(255, 255, 255, 255)),
        fixed(100., 200.),
    );
    let g_legacy = legacy.append(
        legacy.root(),
        NodeKind::Rect(Color(0, 0, 0, 0)),
        fixed(200., 200.),
    );
    legacy.set_effects(
        g_legacy,
        Effects {
            blur_radius: 12.,
            edge_fade: 40.,
            ..Default::default()
        },
    );

    let mut via_sides = split_scene(200., 200., true, BlurFade::all(40.), 12.);
    let p_legacy = render_pixels(200, 200, 1., true, &mut legacy);
    let p_sides = render_pixels(200, 200, 1., true, &mut via_sides);
    assert_eq!(
        p_legacy, p_sides,
        "legacy edge_fade matches BlurFade::all bit-for-bit"
    );

    // Legacy clipped-overhang trick (`examples/zeron.rs`) matches `BlurFade::from_top()`!
    let mut overhang = Scene::new(200., 80.);
    overhang.set_kind(overhang.root(), NodeKind::Container(Layout::Overlay));
    overhang.append(
        overhang.root(),
        NodeKind::Rect(Color(0, 0, 0, 255)),
        fixed(200., 80.),
    );
    overhang.append(
        overhang.root(),
        NodeKind::Rect(Color(255, 255, 255, 255)),
        fixed(100., 80.),
    );
    let clip = overhang.append(
        overhang.root(),
        NodeKind::Container(Layout::Overlay),
        Style {
            width: Some(200.),
            height: Some(80.),
            clip: true,
            ..Default::default()
        },
    );
    let glass = overhang.append(clip, NodeKind::Rect(Color(0, 0, 0, 0)), fixed(360., 160.));
    overhang.set_transform(glass, Transform { x: -80., y: -80. });
    overhang.set_effects(
        glass,
        Effects {
            blur_radius: 12.,
            edge_fade: 80.,
            ..Default::default()
        },
    );
    let mut dir = split_scene(200., 80., true, BlurFade::from_top(), 12.);
    let p_over = render_pixels(200, 80, 1., true, &mut overhang);
    let p_dir = render_pixels(200, 80, 1., true, &mut dir);
    let diff = p_over
        .iter()
        .zip(&p_dir)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(
        diff <= 1,
        "BlurFade::from_top matches legacy overhang ramp within 1/255, got {diff}"
    );
}

#[test]
fn rounded_corners_and_mirrored_edges_preserved_with_directional_blur() {
    let _gpu_fixture = gpu_fixture();
    let mut s = Scene::new(120., 120.);
    s.set_kind(s.root(), NodeKind::Container(Layout::Overlay));
    // Red outside the panel, white/black split inside.
    s.append(
        s.root(),
        NodeKind::Rect(Color(255, 0, 0, 255)),
        fixed(120., 120.),
    );
    let inner = s.append(
        s.root(),
        NodeKind::Rect(Color(0, 0, 0, 255)),
        fixed(80., 80.),
    );
    s.set_transform(inner, Transform { x: 20., y: 20. });
    let half = s.append(
        s.root(),
        NodeKind::Rect(Color(255, 255, 255, 255)),
        fixed(40., 80.),
    );
    s.set_transform(half, Transform { x: 20., y: 20. });
    let glass = s.append(
        s.root(),
        NodeKind::Quad(QuadStyle {
            radius: 24.,
            ..Default::default()
        }),
        fixed(80., 80.),
    );
    s.set_transform(glass, Transform { x: 20., y: 20. });
    s.set_effects(
        glass,
        Effects {
            blur_radius: 10.,
            ..Default::default()
        },
    );
    s.set_blur_fade(glass, BlurFade::from_top());
    let px = render_pixels(120, 120, 1., true, &mut s);
    let rgb = |x: usize, y: usize| {
        let i = (y * 120 + x) * 4;
        (px[i], px[i + 1], px[i + 2])
    };
    // Outside top-left corner curve (21, 21) stays sharp white (no blur, no red).
    assert_eq!(rgb(21, 21), (255, 255, 255));
    // Inside near top-right black half (95, 45): blurred greyscale only, NO red bleed from x=100!
    let (r, g, b) = rgb(95, 45);
    assert_eq!(
        r, g,
        "no external red bleed at mirrored edge: ({r},{g},{b})"
    );
    assert_eq!(
        g, b,
        "no external red bleed at mirrored edge: ({r},{g},{b})"
    );
    // Top center across split (64, 24) is blurred; bottom center (64, 98) is sharp black.
    assert!(rgb(64, 24).0 > 40, "top blurred: {:?}", rgb(64, 24));
    assert!(rgb(64, 98).0 <= 2, "bottom sharp: {:?}", rgb(64, 98));
}

#[test]
fn outside_damage_skips_directional_blur_and_halo_damage_reblurs() {
    let _gpu_fixture = gpu_fixture();
    let mut s = Scene::new(320., 400.);
    s.set_pixel_scale(2.);
    s.set_kind(s.root(), NodeKind::Container(Layout::Overlay));
    s.append(
        s.root(),
        NodeKind::Rect(Color(20, 24, 34, 255)),
        fixed(320., 400.),
    );
    let halo = s.append(
        s.root(),
        NodeKind::Rect(Color(20, 24, 34, 255)),
        fixed(40., 16.),
    );
    s.set_transform(halo, Transform { x: 100., y: 64. });
    let dot = s.append(
        s.root(),
        NodeKind::Rect(Color(60, 220, 120, 255)),
        fixed(24., 24.),
    );
    s.set_transform(dot, Transform { x: 260., y: 320. });
    let overlay = s.append(
        s.root(),
        NodeKind::Rect(Color(0, 0, 0, 0)),
        fixed(320., 400.),
    );
    s.set_effects(
        overlay,
        Effects {
            blur_radius: 16.,
            ..Default::default()
        },
    );
    s.set_blur_fade(overlay, BlurFade::from_top().to(60.));

    let mut gpu = GpuRenderer::new(640, 800).unwrap();
    gpu.set_scale_factor(2.);
    let d = s.flush().damage;
    gpu.render(&s, &d).unwrap();

    // Mutate only the distant dot (y = 320..344, well past sample_bounds ~85):
    // zero blur passes, zero blur texels, single render pass.
    s.set_kind(dot, NodeKind::Rect(Color(240, 80, 90, 255)));
    let d = s.flush().damage;
    let stats = gpu.render(&s, &d).unwrap();
    assert_eq!(stats.blur_passes, 0, "outside damage skips blur: {stats:?}");
    assert_eq!(stats.blur_texels, 0);
    assert_eq!(stats.render_passes, 1);
    let kept = gpu.readback().unwrap();
    let fresh = render_pixels(640, 800, 2., true, &mut {
        let mut f = Scene::new(320., 400.);
        f.set_pixel_scale(2.);
        f.set_kind(f.root(), NodeKind::Container(Layout::Overlay));
        f.append(
            f.root(),
            NodeKind::Rect(Color(20, 24, 34, 255)),
            fixed(320., 400.),
        );
        let h = f.append(
            f.root(),
            NodeKind::Rect(Color(20, 24, 34, 255)),
            fixed(40., 16.),
        );
        f.set_transform(h, Transform { x: 100., y: 64. });
        let dt = f.append(
            f.root(),
            NodeKind::Rect(Color(240, 80, 90, 255)),
            fixed(24., 24.),
        );
        f.set_transform(dt, Transform { x: 260., y: 320. });
        let ov = f.append(
            f.root(),
            NodeKind::Rect(Color(0, 0, 0, 0)),
            fixed(320., 400.),
        );
        f.set_effects(
            ov,
            Effects {
                blur_radius: 16.,
                ..Default::default()
            },
        );
        f.set_blur_fade(ov, BlurFade::from_top().to(60.));
        f
    });
    assert_eq!(
        kept, fresh,
        "outside-damage retained frame matches fresh frame"
    );

    // Mutate inside the Gaussian halo past `to` (y = 64..80): re-blurs and matches fresh!
    s.set_kind(halo, NodeKind::Rect(Color(255, 255, 255, 255)));
    let d = s.flush().damage;
    let stats = gpu.render(&s, &d).unwrap();
    assert_eq!(
        stats.blur_passes, 3,
        "halo damage must trigger blur: {stats:?}"
    );
    let kept = gpu.readback().unwrap();
    let fresh = render_pixels(640, 800, 2., true, &mut {
        let mut f = Scene::new(320., 400.);
        f.set_pixel_scale(2.);
        f.set_kind(f.root(), NodeKind::Container(Layout::Overlay));
        f.append(
            f.root(),
            NodeKind::Rect(Color(20, 24, 34, 255)),
            fixed(320., 400.),
        );
        let h = f.append(
            f.root(),
            NodeKind::Rect(Color(255, 255, 255, 255)),
            fixed(40., 16.),
        );
        f.set_transform(h, Transform { x: 100., y: 64. });
        let dt = f.append(
            f.root(),
            NodeKind::Rect(Color(240, 80, 90, 255)),
            fixed(24., 24.),
        );
        f.set_transform(dt, Transform { x: 260., y: 320. });
        let ov = f.append(
            f.root(),
            NodeKind::Rect(Color(0, 0, 0, 0)),
            fixed(320., 400.),
        );
        f.set_effects(
            ov,
            Effects {
                blur_radius: 16.,
                ..Default::default()
            },
        );
        f.set_blur_fade(ov, BlurFade::from_top().to(60.));
        f
    });
    assert_eq!(
        kept, fresh,
        "halo-damage retained frame matches fresh frame"
    );
}

#[test]
fn adjacent_directional_blurs_batch_into_one_split() {
    let _gpu_fixture = gpu_fixture();
    let mut s = Scene::new(320., 240.);
    s.set_kind(s.root(), NodeKind::Container(Layout::Overlay));
    s.append(
        s.root(),
        NodeKind::Rect(Color(20, 30, 50, 255)),
        fixed(320., 240.),
    );
    s.append(
        s.root(),
        NodeKind::Rect(Color(240, 120, 40, 255)),
        fixed(160., 240.),
    );

    let top = s.append(
        s.root(),
        NodeKind::Rect(Color(10, 14, 22, 40)),
        fixed(320., 48.),
    );
    s.set_effects(
        top,
        Effects {
            blur_radius: 12.,
            ..Default::default()
        },
    );
    s.set_blur_fade(top, BlurFade::from_top());

    let bottom = s.append(
        s.root(),
        NodeKind::Rect(Color(10, 14, 22, 40)),
        fixed(320., 48.),
    );
    s.set_transform(bottom, Transform { x: 0., y: 192. });
    s.set_effects(
        bottom,
        Effects {
            blur_radius: 12.,
            ..Default::default()
        },
    );
    s.set_blur_fade(bottom, BlurFade::from_bottom());

    // Touches both top (y = 48) and bottom (y = 192) on exact pixel edges.
    let left = s.append(
        s.root(),
        NodeKind::Rect(Color(10, 14, 22, 40)),
        fixed(96., 144.),
    );
    s.set_transform(left, Transform { x: 0., y: 48. });
    s.set_effects(
        left,
        Effects {
            blur_radius: 12.,
            ..Default::default()
        },
    );
    s.set_blur_fade(left, BlurFade::from_left());

    let mut gpu = GpuRenderer::new(640, 480).unwrap();
    gpu.set_scale_factor(2.);
    let d = s.flush().damage;
    let stats = gpu.render(&s, &d).unwrap();
    assert_eq!(
        stats.blur_passes, 3,
        "touching non-overlapping directional blurs must share one 3-pass batch: {stats:?}"
    );
}
