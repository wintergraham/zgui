//! CJK text the UI's face lacks falls back to one face per line: its Han,
//! kana and CJK symbols, in every word, from one family at one weight. Each
//! script fell back to its own family, so a Chinese title with a kaomoji
//! ("哔哩哔哩 ( ゜- ゜)つロ 干杯~-bilibili") drew its Han, kana and ゜ from three
//! faces at three weights. Passes over a system with no CJK face.
use cosmic_text::{
    Attrs, AttrsList, BufferLine, Family, FontSystem, LineEnding, Shaping, Weight, fontdb,
};

/// A Chinese title with a kaomoji, then Japanese with the same kana as a
/// word of its own: the word shaped for one line is not served to the other.
const LINES: [&str; 2] = [
    "哔哩哔哩 ( ゜- ゜)つロ 干杯~-bilibili",
    "東京 つロ の天気「晴れ」",
];

fn faces(fonts: &mut FontSystem, text: &str, weight: u16) -> Vec<(char, fontdb::ID)> {
    let attrs = Attrs::new()
        .family(Family::Name("Geist"))
        .weight(Weight(weight));
    let mut line = BufferLine::new(
        text,
        LineEnding::None,
        AttrsList::new(&attrs),
        Shaping::Advanced,
    );
    let shape = line.shape(fonts, 8).clone();
    let mut out = Vec::new();
    for word in shape.spans.iter().flat_map(|span| &span.words) {
        for glyph in &word.glyphs {
            let c = text[glyph.start..].chars().next().unwrap();
            if !c.is_ascii() {
                out.push((c, glyph.font_id));
            }
        }
    }
    out
}

#[test]
fn a_line_of_cjk_text_takes_one_face() {
    let mut fonts = FontSystem::new();
    fonts
        .db_mut()
        .load_font_data(include_bytes!("fonts/GeistVariable-subset.ttf").to_vec());
    for weight in [400, 500, 600] {
        for text in LINES {
            let glyphs = faces(&mut fonts, text, weight);
            // With no CJK face installed, all are the UI face's missing glyph.
            let first = glyphs[0].1;
            let name = |id| {
                fonts
                    .db()
                    .face(id)
                    .map_or(String::new(), |face| face.post_script_name.clone())
            };
            for (c, id) in &glyphs {
                assert_eq!(
                    name(*id),
                    name(first),
                    "{text:?} at {weight}: {c:?} from another face than {:?}",
                    glyphs[0].0
                );
            }
            eprintln!("{text:?} at {weight}: {}", name(first));
        }
    }
}
