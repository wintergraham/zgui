//! Emoji and what surrounds them, as text is edited: their atlas cells taken
//! and given back once each, and a field's caret, clicks and selection where
//! its glyphs are drawn. (Read off the renderer's own glyphs and cells, so
//! beside it rather than in `tests`.)
use super::*;
use zgx::scene::{Color, Layout, Style};

/// The atlas's cells and what it counts as taken agree: each cell once, and
/// none over another.
fn cells_agree(gpu: &GpuRenderer, at: &str) {
    let cells: FxHashMap<(u32, u32), AtlasEntry> = (gpu.entries.values().flatten())
        .map(|e| ((e.x, e.y), *e))
        .collect();
    let mut taken = 0;
    let mut texels = FxHashSet::default();
    for e in cells.values() {
        taken += e.texels();
        for y in e.y - 1..e.y + e.height + 1 {
            texels.extend((e.x - 1..e.x + e.width + 1).map(|x| (x, y)));
        }
    }
    assert_eq!(gpu.shelves.area(), taken, "{at}: counted as taken");
    assert_eq!(texels.len() as u64, taken, "{at}: no cell over another");
}

/// Numbers as good as random, the same every run.
struct Numbers(u32);
impl Numbers {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as usize % end
    }
}

const W: f32 = 640.;
const H: f32 = 240.;
const PIECES: [&str; 44] = [
    "😀",
    "😃",
    "😄",
    "😁",
    "😆",
    "😅",
    "🤣",
    "😂",
    "🙂",
    "🙃",
    "😉",
    "😊",
    "😇",
    "🥰",
    "😍",
    "🤩",
    "😘",
    "😗",
    "😚",
    "😙",
    "👍🏽",
    "👍🏿",
    "👩‍👩‍👧‍👦",
    "🧑🏿‍🚀",
    "👩🏻‍💻",
    "❤️‍🔥",
    "🇯🇵",
    "🇻🇳",
    "🐶",
    "🐱",
    "🦊",
    "🐻",
    "🍎",
    "🍐",
    "🍋",
    "🍓",
    "i",
    "l",
    "a",
    "W",
    "中",
    "文",
    " ",
    " ",
];

/// Lines edited a piece at a time, at 1x and 2x and moved between them, each
/// a mix of emoji met again and again at every offset, far past what the
/// atlas holds: `check` after each step's frame, told the step and scale.
fn edit_emoji(mut check: impl FnMut(&mut GpuRenderer, &Scene, usize, f32)) {
    const SIZES: [f32; 4] = [32., 27., 40., 30.];
    let mut gpu = GpuRenderer::new(W as u32, H as u32).unwrap();
    let mut scene = Scene::new(W, H);
    scene.set_kind(scene.root(), NodeKind::Container(Layout::Column));
    gpu.install_text(&mut scene);
    let kind = |pieces: &[&str], size: f32| NodeKind::Text {
        text: pieces.concat().into(),
        font_size: size,
        color: Color(255, 255, 255, 255),
    };
    let style = || Style {
        width: Some(W),
        height: Some(H / 4.),
        ..Default::default()
    };
    let mut lines: Vec<(NodeId, Vec<&str>, usize)> = (0..4)
        .map(|_| {
            let node = scene.append(scene.root(), kind(&[], 32.), style());
            (node, Vec::new(), 0)
        })
        .collect();
    let mut numbers = Numbers(7);
    let mut given_back = [0, 0];
    for step in 0..480 {
        // Moved to the other display every 60 edits, as a window is.
        let scale = [1., 2.][step / 60 % 2];
        if step % 60 == 0 {
            gpu.resize((W * scale) as u32, (H * scale) as u32);
            gpu.set_scale_factor(scale);
            scene.set_pixel_scale(scale);
            if gpu.take_text_rescaled() {
                scene.fonts_replaced();
            }
        }
        // The last line typed into; now and then another cut or resized.
        let line = if step % 7 == 6 { numbers.below(3) } else { 3 };
        let (node, pieces, size) = &mut lines[line];
        let at = numbers.below(pieces.len() + 1);
        if pieces.len() > 14 || step % 11 == 10 {
            pieces.drain(at / 2..at);
            *size += 1;
        }
        for _ in 0..2 {
            let at = numbers.below(pieces.len() + 1);
            pieces.insert(at, PIECES[numbers.below(PIECES.len())]);
        }
        scene.set_kind(*node, kind(pieces, SIZES[*size % SIZES.len()]));
        scene.flush();
        let before = gpu.entries.len();
        let all = [Rect::new(0., 0., W, H)];
        gpu.render(&scene, &all).unwrap();
        if step % 60 != 0 && gpu.entries.len() < before {
            given_back[step / 60 % 2] += 1;
        }
        check(&mut gpu, &scene, step, scale);
    }
    assert!(
        given_back.iter().all(|&times| times > 0),
        "cells given back at 1x and at 2x: {given_back:?} times"
    );
}

/// (An emoji's cell listed under several offsets was given back once for
/// each: a panic, or a cell handed out twice.)
#[test]
fn edited_emoji_take_and_give_back_each_cell_once() {
    edit_emoji(|gpu, _, step, scale| cells_agree(gpu, &format!("step {step} at {scale}x")));
}

/// (Elsewhere an emoji shows the offset its cell was first drawn at.)
#[cfg(target_os = "macos")]
#[test]
fn edited_emoji_are_drawn_as_afresh() {
    edit_emoji(|gpu, scene, step, scale| {
        if step % 15 != 14 {
            return;
        }
        let shown = gpu.readback().unwrap();
        let mut fresh =
            GpuRenderer::new_with_context(gpu.width, gpu.height, &gpu.context()).unwrap();
        fresh.set_scale_factor(scale);
        let all = [Rect::new(0., 0., W, H)];
        fresh.render(scene, &all).unwrap();
        assert!(
            shown == fresh.readback().unwrap(),
            "step {step} at {scale}x"
        );
    });
}

/// A sharp shadow beside a blurred one draws its glyphs at offsets of its
/// own, in cells no text's glyphs hold: given back, they are drawn again,
/// not read where other glyphs now lie.
#[test]
fn a_sharp_shadows_cells_given_back_are_drawn_again() {
    use zgx::scene::{TextShadow, Transform};
    let (w, h) = (300., 160.);
    let all = [Rect::new(0., 0., w, h)];
    let mut scene = Scene::new(w, h);
    scene.set_kind(scene.root(), NodeKind::Container(Layout::Column));
    let line = |text: &str| NodeKind::Text {
        text: text.into(),
        font_size: 30.,
        color: Color(255, 255, 255, 255),
    };
    let style = || Style {
        width: Some(w),
        height: Some(h / 2.),
        ..Default::default()
    };
    let shadowed = scene.append(scene.root(), line("Hard"), style());
    let other = scene.append(scene.root(), line(""), style());
    let shadow = |x, blur, color| TextShadow {
        offset: Transform { x, y: 36. },
        blur,
        color,
    };
    let shadows = [
        shadow(0.5, 0., Color(255, 0, 0, 255)),
        shadow(120., 2., Color(0, 0, 255, 255)),
    ];
    scene.set_text_shadows(shadowed, Some(shadows.to_vec().into()));
    let mut gpu = GpuRenderer::new(w as u32, h as u32).unwrap();
    gpu.install_text(&mut scene);
    scene.flush();
    gpu.render(&scene, &all).unwrap();
    gpu.trim();
    // Glyphs as tall, taking the cells given back.
    scene.set_kind(other, line("bdfhklBDEFGHKL"));
    scene.flush();
    gpu.render(&scene, &all).unwrap();
    let mut fresh = GpuRenderer::new_with_context(w as u32, h as u32, &gpu.context()).unwrap();
    fresh.render(&scene, &all).unwrap();
    assert!(gpu.readback().unwrap() == fresh.readback().unwrap());
}

/// Where a field puts its caret, a click and its selection, beside where its
/// glyphs are drawn. macOS: there an emoji's advance, and the font Han falls
/// back to, go by the size on the device (`FontStyle::device_scale`).
#[cfg(target_os = "macos")]
mod field_places {
    use super::*;
    use zgx::{
        compose::prelude::*,
        input::{InputEvent, Modifiers, PointerButton},
        widgets::{EditorHandle, Ui},
    };

    const GEIST: &[u8] =
        include_bytes!("../../zgx-desktop/examples/support/fonts/GeistVariable.ttf");
    const W: f32 = 420.;
    const H: f32 = 420.;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Shows {
        /// A one-line field.
        Line,
        /// A text area, wrapping.
        Wrapped,
        /// A text area shown a line at a time (its lines numbered).
        ByLines,
    }

    /// What is drawn as one glyph, a space, or a line's end.
    const LINES: [&[&str]; 4] = [
        &["😀", "😃", "😀", "😀", "😄", "🤣"],
        &["👍🏽", "👩‍👩‍👧‍👦", "🧑🏿‍🚀", "👍🏿", "❤️‍🔥", "🇯🇵", "👩🏻‍💻"],
        &["中", "文", "排", "版", "測", "試", "か", "な", "한", "글"],
        &[
            "a",
            "😀",
            "b",
            " ",
            "中",
            "👍🏽",
            " ",
            "o",
            "k",
            " ",
            "👩‍👩‍👧‍👦",
            "文",
            "z",
            " ",
            "🇯🇵",
            "n",
        ],
    ];

    /// A cluster of the text: its bytes, and where its glyph is drawn, its
    /// pen's place across and its baseline, in points.
    #[derive(Debug)]
    struct Drawn {
        bytes: std::ops::Range<usize>,
        x: f32,
        y: f32,
    }
    struct Field {
        gpu: GpuRenderer,
        ui: Ui,
        editor: EditorHandle,
        clusters: Vec<&'static str>,
    }
    impl Field {
        fn new(shows: Shows, clusters: Vec<&'static str>) -> Self {
            let gpu = GpuRenderer::new(W as u32, H as u32).unwrap();
            crate::text::FontData::new(GEIST)
                .unwrap()
                .install(&mut gpu.text_system().borrow_mut());
            let mut ui = Ui::new(W, H);
            gpu.install_text(&mut ui.scene.borrow_mut());
            let value = ui.signal(clusters.concat());
            let field = match shows {
                Shows::Line => text_input("Name", value).w(400.).h(36.),
                Shows::Wrapped => text_area("Name", value).w(210.).h(400.),
                Shows::ByLines => text_area("Name", value).w(260.).h(400.).line_numbers(true),
            };
            let view = ui.mount(
                div().size(W, H).child(
                    field
                        .id("field")
                        .absolute()
                        .left(10.)
                        .top(10.)
                        .font_family("Geist")
                        .text_size(16.),
                ),
            );
            ui.prepare_frame();
            ui.input.focus(&ui.scene, view.find("field"));
            let editor = ui.focused_editor().expect("the field focused");
            editor.set_wrap(true);
            std::mem::forget(view);
            Self {
                gpu,
                ui,
                editor,
                clusters,
            }
        }
        /// The window moved to a display at `scale`, as an app's is.
        fn move_to(&mut self, scale: f32) {
            self.gpu.resize((W * scale) as u32, (H * scale) as u32);
            self.gpu.set_scale_factor(scale);
            self.ui.scene.borrow_mut().set_pixel_scale(scale);
            if self.gpu.take_text_rescaled() {
                self.ui.scene.borrow_mut().fonts_replaced();
                self.ui.refresh_text_geometry();
            }
            self.frame();
        }
        fn frame(&mut self) {
            self.ui.prepare_frame();
            self.ui.scene.borrow_mut().flush();
            let all = [Rect::new(0., 0., W, H)];
            self.gpu.render(&self.ui.scene.borrow(), &all).unwrap();
        }
        fn nodes(&self) -> Vec<NodeId> {
            let scene = self.ui.scene.borrow();
            let mut nodes = vec![self.editor.node];
            let mut at = 0;
            while let Some(&node) = nodes.get(at) {
                nodes.extend_from_slice(scene.children(node));
                at += 1;
            }
            nodes
        }
        /// Each cluster but the spaces, where its glyph is drawn.
        fn drawn(&self) -> Vec<Drawn> {
            let scene = self.ui.scene.borrow();
            let mut places: Vec<(f32, f32)> = Vec::new();
            for node in self.nodes() {
                let Some(shaped) = self.gpu.shapes.get(&node) else {
                    continue;
                };
                // (Not its lines' numbers.)
                if shaped.text.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let (from, scale) = (scene.bounds(node), shaped.scale);
                places.extend(
                    (shaped.glyphs.iter())
                        .filter(|g| !self.is_space(g.key))
                        .map(|g| {
                            let x = g.x + g.key.x_bin.as_float();
                            (from.x + x / scale, from.y + g.y / scale)
                        }),
                );
            }
            places.sort_by(|a, b| (a.1.total_cmp(&b.1)).then(a.0.total_cmp(&b.0)));
            let mut end = 0;
            let clusters: Vec<_> = (self.clusters.iter())
                .map(|cluster| {
                    end += cluster.len();
                    (*cluster, end - cluster.len()..end)
                })
                .filter(|(cluster, _)| !cluster.trim().is_empty())
                .collect();
            assert_eq!(places.len(), clusters.len(), "a glyph each");
            (clusters.into_iter().zip(places))
                .map(|((_, bytes), (x, y))| Drawn { bytes, x, y })
                .collect()
        }
        /// Whether `key` is a glyph with nothing to draw.
        fn is_space(&self, key: CacheKey) -> bool {
            matches!(self.gpu.entries.get(&AtlasKey::from(key)), Some(None))
        }
        fn select(&mut self, from: usize, to: usize) {
            self.editor.editor.borrow_mut().set_selection(from, to);
            self.editor.refresh();
            self.frame();
        }
        fn click(&mut self, x: f32, y: f32) -> (usize, usize) {
            self.ui.input.forget_clicks();
            let button = PointerButton::Primary;
            for event in [
                InputEvent::PointerDown { x, y, button },
                InputEvent::PointerUp { x, y, button },
            ] {
                self.ui.dispatch_with_modifiers(event, Modifiers::default());
            }
            self.editor.selection()
        }
        /// The selection's boxes, in the window.
        fn washed(&self) -> Vec<Rect> {
            let scene = self.ui.scene.borrow();
            let mut rects = Vec::new();
            for node in self.nodes() {
                if let Some(highlight) = scene.text_highlight(node) {
                    let from = scene.bounds(node);
                    rects.extend(
                        (highlight.rects.iter())
                            .map(|r| Rect::new(from.x + r.x, from.y + r.y, r.width, r.height)),
                    );
                }
            }
            rects
        }
        /// What isn't where the glyphs are drawn, to a point.
        fn misplaced(&mut self) -> Vec<String> {
            let mut wrong = Vec::new();
            let drawn = self.drawn();
            for (i, d) in drawn.iter().enumerate() {
                let (start, end) = (d.bytes.start, d.bytes.end);
                let name = self.clusters.concat()[d.bytes.clone()].to_string();
                self.select(start, start);
                let caret = self.ui.scene.borrow().bounds(self.editor.caret);
                let middle = caret.x + caret.width / 2.;
                if (middle - d.x).abs() > 1. || !(caret.y..caret.y + caret.height).contains(&d.y) {
                    wrong.push(format!("{i} {name}: caret {caret:?}, drawn {d:?}"));
                }
                // The next beside it on its line says how wide it is.
                let Some(next) = (drawn.get(i + 1))
                    .filter(|next| next.bytes.start == end && (next.y - d.y).abs() < 1.)
                else {
                    continue;
                };
                self.select(start, end);
                let washed = self.washed();
                let holds = matches!(washed.as_slice(), [r]
                    if (r.x - d.x).abs() <= 1.
                        && (r.x + r.width - next.x).abs() <= 1.
                        && (r.y..r.y + r.height).contains(&d.y));
                if !holds {
                    wrong.push(format!(
                        "{i} {name}: selected {washed:?}, drawn {d:?} to {}",
                        next.x
                    ));
                }
                for (part, at) in [(0.25, start), (0.75, end)] {
                    let x = d.x + (next.x - d.x) * part;
                    let got = self.click(x, d.y - 4.);
                    if got != (at, at) {
                        wrong.push(format!("{i} {name}: a click {part} across at {got:?}"));
                    }
                }
            }
            wrong
        }
    }

    #[test]
    fn a_fields_caret_clicks_and_selection_lie_where_its_glyphs_are_drawn() {
        let mut wrong = Vec::new();
        for shows in [Shows::Line, Shows::Wrapped, Shows::ByLines] {
            for line in LINES {
                let times = if shows == Shows::Line { 1 } else { 4 };
                let mut field = Field::new(shows, line.repeat(times));
                for scale in [1., 2., 1.5, 1.] {
                    field.move_to(scale);
                    let rows: FxHashSet<u32> =
                        (field.drawn().iter()).map(|d| d.y.round() as u32).collect();
                    assert_eq!(rows.len() > 1, shows != Shows::Line, "{shows:?} {rows:?}");
                    let misplaced = field.misplaced();
                    if let Some(first) = misplaced.first() {
                        let count = misplaced.len();
                        wrong.push(format!(
                            "{shows:?} {} at {scale}x, {count}: {first}",
                            line.concat()
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
