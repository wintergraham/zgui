//! A window scrolling over an item drawn in a layer of its own (a badge at
//! half opacity) can't keep its frame to patch: walking it whole to keep it
//! each frame, then drawing it as usual, did the frame's walk for nothing.
//! Once refused, its scroll frames walk only their damage, while the items
//! that refused it are there as they were; once the layer is gone, the
//! window keeps again within as many frames as it would have. The same of an
//! item whose draws alone refuse it (a gradient along one axis, drawn as a
//! shader fill), known only once the frame is made.
use zgx::{canvas::GradientStop, compose::prelude::*, reactive::Signal, scene::Color, widgets::Ui};
use zgx_gpu::{GpuRenderer, GpuStats, text::FontData};

const GEIST: &[u8] = include_bytes!("fonts/GeistVariable-subset.ttf");
const SIZE: (f32, f32) = (320., 240.);

/// Rows of text in a scroll at `offset`, a badge over them at `opacity`
/// (below 1, in a layer of its own) and a status bar along the foot whose
/// colour `blink` sets (a leaf, a sixth of the window). With `veil`, a
/// gradient the rows fade into above the bar, as over the foot of a chat.
fn view(offset: Signal<f32>, opacity: Signal<f32>, blink: Signal<u32>, veil: Signal<bool>) -> View {
    let rows = column().w_full().children((0..80).map(|i| {
        row()
            .w_full()
            .h(24.)
            .px(8.)
            .items_center()
            .bg(if i % 2 == 0 {
                Color(25, 34, 48, 255)
            } else {
                Color(33, 44, 60, 255)
            })
            .child(text(format!("Row {i}: a line of the list")).text_size(13.))
    }));
    let badge = div()
        .absolute()
        .ml(200.)
        .mt(12.)
        .px(8.)
        .py(4.)
        .rounded(8.)
        .bg(Color(200, 80, 40, 255))
        .reactive_style(move || Styles::new().opacity(opacity.get()))
        .child(text("New").text_size(12.));
    let status = div()
        .absolute()
        .mt(SIZE.1 - 40.)
        .size(SIZE.0, 40.)
        .reactive_style(move || {
            let on = blink.get().is_multiple_of(2);
            Styles::new().bg(Color(40, if on { 160 } else { 90 }, 120, 255))
        });
    let veil = div()
        .absolute()
        .mt(SIZE.1 - 60.)
        .size(SIZE.0, 20.)
        .reactive_style(move || match veil.get() {
            true => Styles::new().bg_gradient(
                std::f32::consts::FRAC_PI_2,
                [
                    GradientStop {
                        offset: 0.,
                        color: Color(16, 20, 28, 0),
                    },
                    GradientStop {
                        offset: 1.,
                        color: Color(16, 20, 28, 255),
                    },
                ],
            ),
            false => Styles::new(),
        });
    div()
        .size(SIZE.0, SIZE.1)
        .bg(Color(16, 20, 28, 255))
        .text_color(Color(232, 236, 242, 255))
        .font_family("Geist")
        .child(scroll(offset).size(SIZE.0, SIZE.1).child(rows))
        .child(badge)
        .child(status)
        .child(veil)
}

struct Window {
    ui: Ui,
    gpu: GpuRenderer,
    offset: Signal<f32>,
    opacity: Signal<f32>,
    blink: Signal<u32>,
    veil: Signal<bool>,
}
impl Window {
    fn new(offset: f32, opacity: f32, blink: u32) -> Self {
        Self::veiled(offset, opacity, blink, false)
    }
    fn veiled(offset: f32, opacity: f32, blink: u32, veil: bool) -> Self {
        let mut gpu = GpuRenderer::new((SIZE.0 * 2.) as u32, (SIZE.1 * 2.) as u32).unwrap();
        gpu.set_scale_factor(2.);
        FontData::new(GEIST.to_vec())
            .unwrap()
            .install(&mut gpu.text_system().borrow_mut());
        let mut ui = Ui::new(SIZE.0, SIZE.1);
        gpu.install_text(&mut ui.scene.borrow_mut());
        let (offset, opacity, blink) = (ui.signal(offset), ui.signal(opacity), ui.signal(blink));
        let veil = ui.signal(veil);
        ui.mount(view(
            offset.clone(),
            opacity.clone(),
            blink.clone(),
            veil.clone(),
        ));
        let mut window = Window {
            ui,
            gpu,
            offset,
            opacity,
            blink,
            veil,
        };
        window.draw();
        window
    }
    fn draw(&mut self) -> GpuStats {
        self.ui.prepare_frame();
        let report = self.ui.scene.borrow_mut().flush();
        self.gpu
            .render(&self.ui.scene.borrow(), &report.damage)
            .unwrap()
    }
    fn matches_afresh(&mut self, what: &str) {
        // Under Direct3D 11 on WARP a scrolled frame's glyphs differ from a
        // fresh one's by a step (#2154, #2390): its keeping is still counted.
        if std::env::var_os("ZGX_D3D11").is_some() {
            return;
        }
        let mut fresh = Window::veiled(
            self.offset.get(),
            self.opacity.get(),
            self.blink.get(),
            self.veil.get(),
        );
        fresh.draw();
        assert!(
            self.gpu.readback().unwrap() == fresh.gpu.readback().unwrap(),
            "{what}: the frame differs from the scene drawn afresh"
        );
    }
}

#[test]
fn a_window_that_cant_be_kept_stops_walking_whole_to_keep_it() {
    let mut window = Window::new(0., 0.5, 0);
    let before = window.gpu.debug_keep_walks();
    for step in 1..=30 {
        window.offset.set(step as f32 * 6.);
        window.draw();
    }
    let walks = window.gpu.debug_keep_walks() - before;
    assert!(
        walks <= 2,
        "30 scroll frames walked the window whole to keep it {walks} times, kept none"
    );
    assert_eq!(window.gpu.debug_kept_items(), None);
    window.matches_afresh("scrolled over the badge");
    // The badge drawn as any other box: the window keeps again at once, as
    // it would have had the badge never been layered, and the status bar's
    // changes patch it.
    window.opacity.set(1.);
    window.draw();
    let kept = (1..=3).position(|blink| {
        window.blink.set(blink);
        window.draw();
        window.gpu.debug_kept_items().is_some()
    });
    assert!(
        kept.is_some(),
        "the window keeps no frame 3 frames after nothing in it is layered"
    );
    for blink in 4..=6 {
        window.blink.set(blink);
        window.draw();
    }
    window.matches_afresh("blinking with the badge opaque");
}

#[test]
fn a_layer_fading_each_frame_is_noted_once_not_each_frame() {
    let mut window = Window::new(0., 0.5, 0);
    for step in 1..=3 {
        window.offset.set(step as f32 * 6.);
        window.draw();
    }
    let blocks = window.gpu.debug_keep_blocks();
    assert_eq!(
        blocks, 1,
        "scrolling over the badge refused the window once"
    );
    // The badge's opacity moving each frame: the same badge still refuses
    // the window, which isn't noted again.
    for step in 4..=20 {
        window.opacity.set(0.5 + step as f32 * 0.01);
        window.offset.set(step as f32 * 6.);
        window.draw();
    }
    assert_eq!(
        window.gpu.debug_keep_blocks(),
        blocks,
        "a fading badge made a block of keeping each frame"
    );
    // Faded in place: scrolling walks only its damage again.
    let before = window.gpu.debug_keep_walks();
    for step in 21..=40 {
        window.offset.set(step as f32 * 6.);
        window.draw();
    }
    let walks = window.gpu.debug_keep_walks() - before;
    assert!(
        walks <= 1,
        "20 scroll frames after the fade walked the window whole {walks} times"
    );
    window.matches_afresh("scrolled after the fade");
}

/// Scrolled by copying its pixels, a window repaints a part of itself each
/// frame (the rows let in, the status bar and the badge): over the share from
/// which leaves alone patch, under the one from which a moved list does. No
/// such frame patches, so none is drawn whole to be kept, whatever the badge
/// does meanwhile.
#[test]
fn a_scroll_copying_its_pixels_is_not_drawn_whole_to_be_kept() {
    let mut window = Window::new(0., 0.5, 0);
    window.gpu.debug_allow_scroll_copies();
    for step in 1..=3 {
        window.offset.set(step as f32 * 20.);
        window.draw();
    }
    let before = (
        window.gpu.debug_keep_walks(),
        window.gpu.debug_scroll_copies(),
    );
    for step in 4..=23 {
        window.opacity.set(0.5 + step as f32 * 0.01);
        window.offset.set(step as f32 * 20.);
        window.draw();
    }
    let walks = window.gpu.debug_keep_walks() - before.0;
    let copies = window.gpu.debug_scroll_copies() - before.1;
    assert_eq!(copies, 20, "each scroll frame copied its pixels");
    assert!(
        walks <= 2,
        "20 scroll frames under a fading badge were drawn whole {walks} times"
    );
    window.matches_afresh("scrolled under a fading badge");
}

/// A badge fading as the window scrolls is as much in the way each frame as
/// one at rest: none of them is walked whole to find that out (Ask's chat,
/// a column fading in over it: 141 of its scroll's frames were).
#[test]
fn a_scroll_under_a_fading_layer_is_not_walked_whole_to_be_kept() {
    let mut window = Window::new(0., 0.4, 0);
    let before = window.gpu.debug_keep_walks();
    for step in 1..=30 {
        window.opacity.set(0.4 + step as f32 * 0.01);
        window.offset.set(step as f32 * 6.);
        window.draw();
    }
    let walks = window.gpu.debug_keep_walks() - before;
    assert!(
        walks <= 1,
        "30 scroll frames under a fading badge walked the window whole {walks} times"
    );
    window.matches_afresh("scrolled under a fading badge");
}

/// Ask's chat: a scroll over most of the window, its rows fading into a
/// gradient at its foot. The gradient draws as a shader fill, which no kept
/// frame holds, and that shows only in the frame's draws, once it is made.
/// Its scroll frames were drawn whole to be kept one after another (up to
/// seven and more in a row, four times the work), and none ever was.
#[test]
fn a_scroll_under_a_gradient_is_not_drawn_whole_again_and_again() {
    let mut window = Window::veiled(0., 1., 0, true);
    let before = window.gpu.debug_keep_walks();
    for step in 1..=30 {
        window.offset.set(step as f32 * 6.);
        window.draw();
        assert_eq!(
            window.gpu.debug_kept_items(),
            None,
            "a frame with a shader fill was kept: this test's case is gone"
        );
    }
    let walks = window.gpu.debug_keep_walks() - before;
    assert!(
        walks <= 1,
        "30 scroll frames were drawn whole to be kept {walks} times, none kept"
    );
    window.matches_afresh("scrolled under the gradient");
    // The gradient gone, nothing is in the way: the window keeps again.
    window.veil.set(false);
    window.draw();
    let kept = (1..=3).any(|blink| {
        window.blink.set(blink);
        window.draw();
        window.gpu.debug_kept_items().is_some()
    });
    assert!(
        kept,
        "the window keeps no frame 3 frames after its gradient went"
    );
    for blink in 4..=6 {
        window.blink.set(blink);
        window.draw();
    }
    window.matches_afresh("blinking with the gradient gone");
}

/// A frame meant to be kept and refused draws what it needed to, not the
/// whole window: the gradient, coming into a window kept until then.
#[test]
fn a_frame_refused_draws_only_its_damage() {
    let mut window = Window::new(0., 1., 0);
    for blink in 1..=4 {
        window.blink.set(blink);
        window.draw();
    }
    assert!(
        window.gpu.debug_kept_items().is_some(),
        "nothing was kept to lose"
    );
    window.veil.set(true);
    let stats = window.draw();
    let whole = (SIZE.0 * 2. * SIZE.1 * 2.) as u64;
    assert!(
        stats.damaged_pixels * 4 <= whole,
        "a gradient over a twelfth of the window drew {} of its {whole} pixels",
        stats.damaged_pixels
    );
    window.matches_afresh("the gradient over a window kept until then");
}
