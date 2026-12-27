//! On macOS an emoji below 25 pixels on the device is set larger, as Core
//! Text sets Apple Color Emoji and Chrome, laying out in device pixels,
//! lays it out and draws it: at 1x a 16 px 😀 advances 20 px and its
//! picture is as large (Chrome's `text_emoji_sizes`: 12 → 15, 16 → 20,
//! 20 → 22, from 24 its size), and at 2x every size is its own.
use zgx::{compose::ViewHandle, compose::prelude::*, scene::Color, widgets::Ui};
use zgx_gpu::GpuRenderer;

const GEIST: &[u8] = include_bytes!("../../zgx-desktop/examples/support/fonts/GeistVariable.ttf");

/// A 😀 at `size` after Geist (the parity scene's) in a window at `scale`,
/// drawn from Apple Color Emoji: its
/// text's width, and its picture's coloured ink, width by height, in device
/// pixels.
fn smiley(size: f32, scale: f32) -> (f32, (u32, u32)) {
    let (w, h) = (4. * size, 3. * size);
    let (dw, dh) = ((w * scale) as u32, (h * scale) as u32);
    let mut gpu = GpuRenderer::new(dw, dh).expect("a GPU adapter");
    gpu.set_scale_factor(scale);
    zgx_gpu::text::FontData::new(GEIST)
        .unwrap()
        .install(&mut gpu.text_system().borrow_mut());
    let mut ui = Ui::new(w, h);
    ui.scene.borrow_mut().set_pixel_scale(scale);
    gpu.install_text(&mut ui.scene.borrow_mut());
    let view: ViewHandle = ui.mount(
        div().w(w).h(h).bg(Color(255, 255, 255, 255)).child(
            text("😀")
                .id("emoji")
                .absolute()
                .left(size / 2.)
                .top(size / 2.)
                .font_family("Geist")
                .text_size(size),
        ),
    );
    ui.prepare_frame();
    let width = ui.scene.borrow().bounds(view.find("emoji").unwrap()).width;
    let damage = ui.scene.borrow_mut().flush().damage;
    gpu.render(&ui.scene.borrow(), &damage).unwrap();
    let pixels = gpu.readback().unwrap();
    let (mut x0, mut x1, mut y0, mut y1) = (dw, 0, dh, 0);
    for y in 0..dh {
        for x in 0..dw {
            let p = &pixels[((y * dw + x) * 4) as usize..][..3];
            if p.iter().max().unwrap() - p.iter().min().unwrap() > 40 {
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x + 1), y0.min(y), y1.max(y + 1));
            }
        }
    }
    (width, (x1.saturating_sub(x0), y1.saturating_sub(y0)))
}

#[test]
fn an_emoji_is_set_at_core_texts_size_for_its_size_on_the_device() {
    for (size, advance) in [(12., 15.), (16., 20.), (20., 22.), (24., 24.), (32., 32.)] {
        let (width, _) = smiley(size, 1.);
        assert_eq!(width, advance, "a {size} px emoji's advance at 1x");
        let (width, _) = smiley(size, 2.);
        assert_eq!(width, size, "a {size} px emoji's advance at 2x");
    }
}

#[test]
fn an_emoji_set_larger_is_drawn_larger() {
    // Chrome's 16 px 😀 at 1x: 18 by 19 pixels of ink (its own size's, 16).
    let (_, (w, h)) = smiley(16., 1.);
    assert!(w >= 18 && h >= 18, "{w} by {h}");
    // At 2x its size's: 32 device pixels, less its edge's antialiasing.
    let (_, (w, h)) = smiley(16., 2.);
    assert!(
        (29..=32).contains(&w) && (29..=32).contains(&h),
        "{w} by {h}"
    );
}

/// A focused field of `text` at 16 px with lines `line` tall (normal for
/// `None`) at `scale`: how far its caret, at the text's end, stands from the
/// text's start, and how wide the same text is on its own.
fn caret_and_width(text_: &str, line: Option<f32>, scale: f32) -> (f32, f32) {
    let mut gpu = GpuRenderer::new(16, 16).expect("a GPU adapter");
    gpu.set_scale_factor(scale);
    zgx_gpu::text::FontData::new(GEIST)
        .unwrap()
        .install(&mut gpu.text_system().borrow_mut());
    let mut ui = Ui::new(600., 100.);
    ui.scene.borrow_mut().set_pixel_scale(scale);
    gpu.install_text(&mut ui.scene.borrow_mut());
    let lines = |view: View| match line {
        Some(line) => view.line_height(line),
        None => view,
    };
    let view = ui.mount(
        div()
            .size(600., 100.)
            .child(lines(
                text_input("Name", ui.signal(text_.to_string()))
                    .id("field")
                    .absolute()
                    .left(10.)
                    .top(10.)
                    .w(500.)
                    .h(36.)
                    .font_family("Geist")
                    .text_size(16.),
            ))
            .child(lines(
                text(text_.to_string())
                    .id("text")
                    .absolute()
                    .left(10.)
                    .top(60.)
                    .font_family("Geist")
                    .text_size(16.),
            )),
    );
    ui.prepare_frame();
    let field = view.find("field").expect("the field");
    ui.input.focus(&ui.scene, Some(field));
    let editor = ui.focused_editor().expect("the field focused");
    (editor.editor.borrow_mut()).set_selection(text_.len(), text_.len());
    editor.refresh();
    ui.prepare_frame();
    let scene = ui.scene.borrow();
    let (mut shown, mut caret) = (None, None);
    let mut nodes = vec![field];
    while let Some(id) = nodes.pop() {
        match scene.kind(id) {
            zgx::scene::NodeKind::Text { .. } => shown = Some(scene.bounds(id)),
            zgx::scene::NodeKind::Rect(_) => caret = Some(scene.bounds(id)),
            _ => {}
        }
        nodes.extend_from_slice(scene.children(id));
    }
    let (shown, caret) = (shown.expect("its text"), caret.expect("its caret"));
    let width = scene.bounds(view.find("text").unwrap()).width;
    (caret.x + caret.width / 2. - shown.x, width)
}

#[test]
fn a_fields_caret_stands_at_the_end_of_its_emoji_at_every_scale() {
    // (Laid out as at 1x, the caret stood 26 points past the second at 2x.)
    for text in ["😀😀😀😀😀😀😀", "👩‍👩‍👧‍👦 👍🏽 🇯🇵 🇻🇳 ❤️‍🔥 1️⃣ ☺︎ ☺️", "中文排版测试"]
    {
        for line in [None, Some(24.)] {
            for scale in [1., 1.5, 2.] {
                let (caret, width) = caret_and_width(text, line, scale);
                assert!(
                    (caret - width).abs() <= 1.,
                    "{text} at {scale}x, lines {line:?}: the caret at {caret}, the text {width} wide"
                );
            }
        }
    }
}
