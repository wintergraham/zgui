//! What a huge paste into a wrapping text area costs: the frame it lands in, the next key's, and a scroll's.
//! Run: cargo run --release -p zgx-gpu --example paste_bench
use std::time::Instant;
use zgx::{
    compose::prelude::*,
    text_layout::{FontStyle, TextLayout},
    widgets::Ui,
};

fn main() {
    let words = "the renderer keeps every glyph it drew and lays out only what shows, ";
    let prose = |bytes: usize| words.repeat(bytes / words.len() + 1);
    let cases = [
        ("lines 1 MB", prose(1 << 20).replace(", ", ",\n")),
        ("one line 16 KB", prose(16 << 10)),
        ("one line 64 KB", prose(64 << 10)),
        ("one line 256 KB", prose(256 << 10)),
        ("one line 1 MB", prose(1 << 20)),
        ("no spaces 256 KB", "abcdef0123456789".repeat(16 << 10)),
    ];
    for (name, text) in cases {
        let mut gpu = zgx_gpu::GpuRenderer::new(400, 200).expect("renderer");
        let fonts = gpu.text_system();
        let mut ui = Ui::new(400., 200.);
        ui.scene.borrow_mut().set_font_text_shaper(
            move |text: &str, size, width, font: &FontStyle| -> Box<dyn TextLayout> {
                Box::new(zgx_gpu::text::ShapedText::with_font(
                    &mut fonts.borrow_mut(),
                    text,
                    size,
                    width,
                    font,
                ))
            },
        );
        let value = ui.signal(String::new());
        let view = ui.mount(
            text_area("Message", value.clone())
                .size(360., 152.)
                .text_size(14.)
                .line_height(19.),
        );
        ui.prepare_frame();
        ui.input.focus(&ui.scene, Some(view.node()));
        let editor = ui.focused_editor().unwrap();
        editor.set_wrap(true);
        editor.set_highlighter(Some(std::rc::Rc::new(|_: &str, n| (Vec::new(), n + 1))));
        let mut frame = |ui: &mut Ui| {
            let at = Instant::now();
            ui.prepare_frame();
            let laid = at.elapsed();
            let mut scene = ui.scene.borrow_mut();
            let damage = scene.flush().damage;
            if let Err(error) = gpu.render(&scene, &damage) {
                println!("  no frame: {error}");
            }
            (laid, at.elapsed() - laid)
        };
        frame(&mut ui);
        let at = Instant::now();
        editor.paste(&text);
        let pasted = at.elapsed();
        let (laid, drawn) = frame(&mut ui);
        let at = Instant::now();
        editor.paste("x");
        let key = at.elapsed();
        let (key_laid, key_drawn) = frame(&mut ui);
        println!(
            "{name:18} paste {pasted:>8.1?} + layout {laid:>8.1?} + draw {drawn:>8.1?}   key {key:>8.1?} + {key_laid:>8.1?} + {key_drawn:>8.1?}"
        );
    }
}
