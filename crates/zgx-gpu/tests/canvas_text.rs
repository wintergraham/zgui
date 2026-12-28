//! A canvas's text on screen: in its drawing's order, under a shape drawn
//! after it and over one drawn before, and cut by the clips open where it
//! was drawn.
use zgx::canvas::{Canvas, CanvasText, FillRule, Path, TextAnchor, TextBaseline};
use zgx::compose::prelude::*;
use zgx::scene::{CanvasView, Color, NodeKind, Rect};
use zgx::widgets::Ui;
use zgx_gpu::GpuRenderer;

const W: f32 = 160.;
const H: f32 = 100.;
const WHITE: Color = Color(255, 255, 255, 255);
const RED: Color = Color(220, 30, 30, 255);

fn label(text: &str, x: f32, y: f32, size: f32) -> CanvasText {
    CanvasText {
        text: text.into(),
        x,
        y,
        size,
        color: Color(0, 0, 0, 255),
        font: zgx::text_layout::FontStyle {
            weight: 900,
            ..Default::default()
        },
        anchor: TextAnchor::Start,
        baseline: TextBaseline::Top,
        width: f32::INFINITY,
        known_size: zgx::canvas::KnownSize::NONE,
    }
}

/// `draw` shown on the GPU in a `W` by `H` window, under `view`: its pixels,
/// and how many canvas nodes the scene holds.
fn shown(draw: impl Fn() -> Canvas + 'static, view: Option<CanvasView>) -> (Vec<u8>, usize) {
    let mut gpu = GpuRenderer::new(W as u32, H as u32).unwrap();
    let mut ui = Ui::new(W, H);
    gpu.install_text(&mut ui.scene.borrow_mut());
    let mut board = canvas(move |_| draw()).w(W).h(H);
    if let Some(view) = view {
        board = board.canvas_view(move || view);
    }
    let handle = ui.mount(div().w(W).h(H).child(board));
    ui.prepare_frame();
    let damage = ui.scene.borrow_mut().flush().damage;
    gpu.render(&ui.scene.borrow(), &damage).unwrap();
    let canvases = {
        let scene = ui.scene.borrow();
        let mut count = 0;
        let mut stack = vec![scene.root()];
        while let Some(node) = stack.pop() {
            count += usize::from(matches!(scene.kind(node), NodeKind::Canvas(_)));
            stack.extend(scene.children(node).iter().copied());
        }
        count
    };
    std::mem::forget(handle);
    (gpu.readback().unwrap(), canvases)
}

/// How many pixels within `area` are dark (ink), and how many are neither
/// ink nor `ground` within 40.
fn ink(pixels: &[u8], area: Rect, ground: Color) -> (usize, usize) {
    let (mut dark, mut other) = (0, 0);
    for y in area.y as usize..(area.y + area.height) as usize {
        for x in area.x as usize..(area.x + area.width) as usize {
            let at = 4 * (y * W as usize + x);
            let p = &pixels[at..at + 3];
            if p.iter().all(|c| *c < 90) {
                dark += 1;
            }
            if p.iter()
                .zip([ground.0, ground.1, ground.2])
                .any(|(a, b)| a.abs_diff(b) > 40)
            {
                other += 1;
            }
        }
    }
    (dark, other)
}

#[test]
fn a_shape_drawn_after_a_text_covers_it_and_one_before_lies_under_it() {
    let draw = || {
        let mut c = Canvas::new();
        c.fill(Path::rectangle(Rect::new(0., 0., W, H)), WHITE);
        c.text(label("WWWWWW", 4., 4., 28.));
        // Over the first text's left half.
        c.fill(Path::rectangle(Rect::new(0., 0., 60., H)), RED);
        // A text over it.
        c.text(label("WW", 4., 55., 28.));
        c
    };
    for view in [
        None,
        Some(CanvasView {
            x: 0.,
            y: 0.,
            scale: 1.,
        }),
    ] {
        let (pixels, canvases) = shown(draw, view);
        // Panned and zoomed, its text is in its raster with its shapes:
        // one node, the layers drawn into it.
        let layers = if view.is_some() { 1 } else { 2 };
        assert_eq!(canvases, layers, "a layer for what covers the text");
        let (_, other) = ink(&pixels, Rect::new(0., 0., 56., 40.), RED);
        assert_eq!(other, 0, "the first text hidden under the red ({view:?})");
        let (dark, _) = ink(&pixels, Rect::new(64., 4., 90., 34.), WHITE);
        assert!(dark > 50, "its right half shows: {dark}");
        let (dark, _) = ink(&pixels, Rect::new(4., 55., 52., 34.), RED);
        assert!(dark > 50, "the second text over the red: {dark}");
    }
    // Zoomed twice and moved: the layers move together.
    let (pixels, _) = shown(
        draw,
        Some(CanvasView {
            x: -40.,
            y: 0.,
            scale: 2.,
        }),
    );
    // The red spans 0 to 80 across now; the first text runs past it.
    let (_, other) = ink(&pixels, Rect::new(0., 0., 76., 70.), RED);
    assert_eq!(other, 0, "hidden, zoomed");
    let (dark, _) = ink(&pixels, Rect::new(84., 8., 70., 60.), WHITE);
    assert!(dark > 100, "shown past the red, zoomed: {dark}");
}

#[test]
fn a_text_clear_of_what_follows_draws_in_one_layer() {
    let (pixels, canvases) = shown(
        || {
            let mut c = Canvas::new();
            c.fill(Path::rectangle(Rect::new(0., 0., W, H)), WHITE);
            c.text(label("WW", 4., 4., 28.));
            c.fill(Path::rectangle(Rect::new(100., 60., 40., 30.)), RED);
            c
        },
        None,
    );
    assert_eq!(canvases, 1);
    let (dark, _) = ink(&pixels, Rect::new(4., 4., 60., 34.), WHITE);
    assert!(dark > 50, "{dark}");
}

#[test]
fn a_clip_cuts_the_text_drawn_while_it_is_open() {
    let draw = |round: bool| {
        move || {
            let mut c = Canvas::new();
            c.fill(Path::rectangle(Rect::new(0., 0., W, H)), WHITE);
            let card = Rect::new(20., 10., 80., 80.);
            let path = if round {
                Path::ellipse(card).unwrap()
            } else {
                Path::rectangle(card)
            };
            c.clip(path, FillRule::Winding);
            // Lines running past the card on both sides.
            for row in 0..5 {
                c.text(label("WWWWWWWW", 0., row as f32 * 20., 22.));
            }
            c.restore();
            // Not cut: drawn after the clip closed.
            c.text(label("WW", 108., 60., 22.));
            c
        }
    };
    let (pixels, _) = shown(draw(false), None);
    let (_, other) = ink(&pixels, Rect::new(0., 0., 19., H), WHITE);
    assert_eq!(other, 0, "nothing left of the card");
    let (_, other) = ink(&pixels, Rect::new(101., 0., 6., H), WHITE);
    assert_eq!(other, 0, "nothing right of it");
    let (dark, _) = ink(&pixels, Rect::new(20., 10., 80., 80.), WHITE);
    assert!(dark > 400, "inside it: {dark}");
    // Its top left 10 by 10, all of it past a circle of radius 40.
    let corner = Rect::new(20., 10., 10., 10.);
    let (square_corner, _) = ink(&pixels, corner, WHITE);
    assert!(square_corner > 5, "ink in its corner: {square_corner}");
    let (dark, _) = ink(&pixels, Rect::new(108., 60., 50., 30.), WHITE);
    assert!(dark > 50, "after the clip: {dark}");
    // A circle cuts the corners off.
    let (pixels, _) = shown(draw(true), None);
    let (_, other) = ink(&pixels, corner, WHITE);
    assert_eq!(other, 0, "outside the circle");
    let (dark, _) = ink(&pixels, Rect::new(40., 30., 40., 40.), WHITE);
    assert!(dark > 200, "inside it: {dark}");
}

/// A canvas that pans and zooms lays its text out in points once, for every
/// scale: `measure_text` in its drawing gives the width it has there.
#[cfg(target_os = "macos")]
#[test]
fn an_emoji_drawn_into_a_canvas_measures_as_laid_out_there() {
    for scale in [1., 2.] {
        let (gpu, mut ui) = (GpuRenderer::new(16, 16).unwrap(), Ui::new(W, H));
        ui.scene.borrow_mut().set_pixel_scale(scale);
        gpu.install_text(&mut ui.scene.borrow_mut());
        let widths = ui.signal(Vec::new());
        let measured = widths.clone();
        let board = canvas(move |_| {
            let (width, _) =
                zgx::canvas::measure_text("\u{1F600}", 16., &Default::default()).unwrap();
            measured.set(vec![width]);
            Canvas::new()
        });
        let handle = ui.mount(board.w(W).h(H).canvas_view(|| CanvasView {
            x: 0.,
            y: 0.,
            scale: 1.,
        }));
        ui.prepare_frame();
        std::mem::forget(handle);
        assert_eq!(widths.get(), [20.], "at {scale}x");
    }
}

/// A label anchored by its middle or its end lies by the width it is drawn
/// at, and `measure_text` gives that width: on macOS an emoji's is its size's
/// on the device (16 px at 2x, 20 at 1x).
#[cfg(target_os = "macos")]
#[test]
fn an_anchored_emoji_lies_by_its_width_on_the_device() {
    let line = "\u{1F600}\u{1F600}\u{1F600}\u{1F600}";
    for (scale, width) in [(1., 80.), (1.5, 64.), (2., 64.)] {
        for (anchor, x) in [
            (TextAnchor::Start, 20.),
            (TextAnchor::Center, 80.),
            (TextAnchor::End, 150.),
        ] {
            let (w, h) = ((W * scale) as u32, (H * scale) as u32);
            let mut gpu = GpuRenderer::new(w, h).unwrap();
            gpu.set_scale_factor(scale);
            let mut ui = Ui::new(W, H);
            ui.scene.borrow_mut().set_pixel_scale(scale);
            gpu.install_text(&mut ui.scene.borrow_mut());
            let board = canvas(move |_| {
                let mut c = Canvas::new();
                let text = CanvasText {
                    anchor,
                    ..label(line, x, 30., 16.)
                };
                let (measured, _) = zgx::canvas::measure_text(line, 16., &text.font).unwrap();
                assert!(
                    (measured - width).abs() < 0.1,
                    "{measured} wide at {scale}x"
                );
                c.fill(Path::rectangle(Rect::new(0., 0., W, H)), WHITE);
                c.text(text);
                c
            });
            let handle = ui.mount(div().w(W).h(H).child(board.w(W).h(H)));
            ui.prepare_frame();
            let damage = ui.scene.borrow_mut().flush().damage;
            gpu.render(&ui.scene.borrow(), &damage).unwrap();
            std::mem::forget(handle);
            let pixels = gpu.readback().unwrap();
            let inked: Vec<u32> = (0..w)
                .filter(|x| {
                    (0..h).any(|y| {
                        pixels[((y * w + x) * 4) as usize..][..3]
                            .iter()
                            .any(|c| *c < 200)
                    })
                })
                .collect();
            let middle = (inked[0] + inked[inked.len() - 1] + 1) as f32 / 2. / scale;
            let expected = match anchor {
                TextAnchor::Start => x + width / 2.,
                TextAnchor::Center => x,
                TextAnchor::End => x - width / 2.,
            };
            assert!(
                (middle - expected).abs() <= 1.5,
                "{anchor:?} at {scale}x: its middle at {middle}, not {expected}"
            );
        }
    }
}
