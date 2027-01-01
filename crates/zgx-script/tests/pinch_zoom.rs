//! `pinch_zoom = state` as an app uses it: round a whole page, under the
//! window's own empty layers (its menus', its dialogs').
mod common;

use common::Harness;
use zgx::input::InputEvent;

/// A page in its card beside a sidebar, with what floats over the window on
/// top: a layer that takes no pointer, and a scrim that does once `scrim`.
const APP: &str = r##"
    local zoom = ui.state("zoom", 1)
    local scrim = ui.state("scrim", false)
    local offset = ui.state("offset", 0)
    ui.command { id = "scrim", run = function() scrim:set(true) end }
    ui.command { id = "elsewhere", run = function() zoom:set(1) end }
    local function page()
        return ui.overlay { id = "page", w_full = true, h_full = true, relative = true, pinch_zoom = zoom,
            ui.column { w_full = true, h_full = true, bg = "#202020",
                ui.scroll { id = "scroll", w_full = true, h = 300, offset = offset, ui.div { w = 100, h = 1000 } } } }
    end
    return ui.overlay { w = 500, h = 300,
        -- Listens, as a shell's card does for a dropped file.
        ui.row { w_full = true, h_full = true, on_press = function() end,
            ui.div { id = "side", w = 100, h_full = true, bg = "#404040" },
            ui.div { w = 400, h_full = true, overflow = "hidden", page() } },
        ui.overlay { absolute = true, left = 0, top = 0, right = 0, bottom = 0, pointer_events = false,
            ui.show(function() return scrim:get() end, ui.div { absolute = true, left = 0, top = 0, right = 0, bottom = 0,
                pointer_events = true, on_press = function() end }) },
        ui.text { id = "level", absolute = true, w = 1, h = 1, function() return string.format("%.2f", zoom:get()) end },
        ui.text { id = "offset", absolute = true, w = 1, h = 1, function() return string.format("%.0f", offset:get()) end },
    }"##;

impl Harness {
    fn pinch(&mut self, x: f32, y: f32, delta: f32) {
        self.ui.dispatch(InputEvent::Pinch { x, y, delta });
        self.frames(2);
    }
    fn wheel(&mut self, delta_y: f32) {
        self.ui.dispatch(InputEvent::Scroll {
            x: 300.,
            y: 150.,
            delta_x: 0.,
            delta_y,
        });
        self.frames(2);
    }
    /// Where the page shows, across and down.
    fn page(&mut self) -> (f32, f32, f32) {
        let page = self.find("page").unwrap();
        let shown = self.ui.scene.borrow().transformed_bounds(page);
        (shown.x, shown.y, shown.width)
    }
}

#[test]
fn a_pinch_a_scroll_and_a_double_tap_reach_a_page_under_an_apps_layers() {
    let mut h = Harness::inline(APP);
    h.frames(2);
    // Beside the page it is nobody's.
    h.pinch(50., 150., 0.5);
    assert_eq!(h.text("level"), "1.00");
    // Over it, about the fingers, though nothing under them listens.
    h.pinch(300., 150., 1.);
    assert_eq!((h.text("level"), h.error()), ("2.00".into(), None));
    assert_eq!(h.page(), (-100., -150., 800.));
    // A scroll moves the view, and what is left of it the page.
    h.wheel(100.);
    assert_eq!((h.page().1, h.text("offset")), (-250., "0".into()));
    h.wheel(100.);
    assert_eq!(h.page().1, -300.);
    assert_ne!(h.text("offset"), "0", "at its edge the page scrolls");
    // The app puts it back, as for another page.
    assert!(h.host.run_command("elsewhere"));
    h.frames(2);
    assert_eq!(
        (h.text("level"), h.page()),
        ("1.00".into(), (100., 0., 400.))
    );
    // Two fingers' double tap, in and out.
    for shown in ["2.00", "1.00"] {
        assert!(h.ui.smart_magnify(300., 150.));
        std::thread::sleep(std::time::Duration::from_millis(250));
        h.frames(2);
        assert_eq!(h.text("level"), shown);
    }
    // Under a scrim that takes the pointer, it rests.
    assert!(h.host.run_command("scrim"));
    h.frames(2);
    h.pinch(300., 150., 1.);
    assert_eq!(h.text("level"), "1.00");
}
