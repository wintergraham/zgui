//! `backdrop_fade` in Luau: directional sides, `{ from, start, to }`,
//! per-side lists/maps, legacy scalar numbers, and reactive updates.
mod common;

use common::Harness;
use zgx::layout::Length;
use zgx::scene::{BlurFade, BlurSide};

#[test]
fn backdrop_fade_forms_lower_to_scene() {
    let mut h = Harness::inline(
        r#"
local mode = ui.state("mode", "top")
return ui.column {
    ui.div { id = "scalar", backdrop_blur = 16, backdrop_fade = 24 },
    ui.div { id = "top", backdrop_blur = 16, backdrop_fade = "top" },
    ui.div { id = "bottom", backdrop_blur = 16, backdrop_fade = "bottom" },
    ui.div { id = "left", backdrop_blur = 16, backdrop_fade = "left" },
    ui.div { id = "right", backdrop_blur = 16, backdrop_fade = "right" },
    ui.div { id = "spec", backdrop_blur = 16, backdrop_fade = { from = "top", start = 20, to = 96 } },
    ui.div { id = "pct", backdrop_blur = 16, backdrop_fade = { from = "bottom", start = "25%", to = "100%" } },
    ui.div { id = "list", backdrop_blur = 16, backdrop_fade = { 12, 0, 24, 0 } },
    ui.div { id = "map", backdrop_blur = 16, backdrop_fade = { top = 10, bottom = 30 } },
    ui.div { id = "reactive", backdrop_blur = 16, backdrop_fade = mode },
    ui.button { id = "to_num", on_click = ui.set(mode, 18), "num" },
    ui.button { id = "to_spec", on_click = function() mode:set({ from = "right", to = 48 }) end, "spec" },
}
"#,
    );
    assert_eq!(h.error(), None);
    let fade = |h: &mut Harness, id: &str| {
        let node = h.find(id).unwrap_or_else(|| panic!("no node `{id}`"));
        let scene = h.ui.scene.borrow();
        (scene.effects(node).edge_fade, scene.blur_fade(node))
    };
    assert_eq!(fade(&mut h, "scalar"), (24., BlurFade::None));
    assert_eq!(fade(&mut h, "top"), (0., BlurFade::from_top()));
    assert_eq!(fade(&mut h, "bottom"), (0., BlurFade::from_bottom()));
    assert_eq!(fade(&mut h, "left"), (0., BlurFade::from_left()));
    assert_eq!(fade(&mut h, "right"), (0., BlurFade::from_right()));
    assert_eq!(
        fade(&mut h, "spec"),
        (
            0.,
            BlurFade::From {
                side: BlurSide::Top,
                start: Length::Px(20.),
                end: Length::Px(96.),
            }
        )
    );
    assert_eq!(
        fade(&mut h, "pct"),
        (
            0.,
            BlurFade::From {
                side: BlurSide::Bottom,
                start: Length::Percent(0.25),
                end: Length::Percent(1.),
            }
        )
    );
    assert_eq!(
        fade(&mut h, "list"),
        (0., BlurFade::sides(12., 0., 24., 0.))
    );
    assert_eq!(fade(&mut h, "map"), (0., BlurFade::sides(10., 0., 30., 0.)));
    assert_eq!(fade(&mut h, "reactive"), (0., BlurFade::from_top()));

    // Switch reactive state from directional string to legacy scalar and back.
    h.click("to_num");
    h.frame();
    assert_eq!(fade(&mut h, "reactive"), (18., BlurFade::None));

    h.click("to_spec");
    h.frame();
    assert_eq!(
        fade(&mut h, "reactive"),
        (
            0.,
            BlurFade::From {
                side: BlurSide::Right,
                start: Length::Px(0.),
                end: Length::Px(48.),
            }
        )
    );
}
