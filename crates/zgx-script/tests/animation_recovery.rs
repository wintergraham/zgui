//! The executor drops a task that unwinds. A restyle at the end of the
//! animation batch must not leave the view without a clock.
use zgx_script::{Value, testing::TestApp};

#[test]
fn a_contained_restyle_panic_does_not_stop_later_animations_and_timers() {
    let mut app = TestApp::inline(
        r##"
        local width = ui.shared("width", 10)
        local status = ui.state("status", "waiting")
        anime.animate(width, { value = 20, duration = 100 })
        ui.command { id = "reply", run = function()
            anime.createTimer { duration = 50, onComplete = function() status:set("done") end }
            anime.animate("#word", { opacity = { 0, 1 }, delay = 30, duration = 100 })
        end }
        return ui.column {
            ui.text { "{status}", id = "label" },
            ui.div { id = "word", w = width, h = 10, opacity = 0 },
        }"##,
    );
    let width = app.host.shared("width", 10.).signal();
    let mut failed = false;
    let _effect = app.ui.runtime.effect_now(move || {
        if matches!(width.get(), Value::Num(w) if w > 10.) && !failed {
            failed = true;
            panic!("restyle during animation");
        }
    });
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.frames(4)))
        .expect_err("the frame fault must still reach desktop containment");
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"restyle during animation")
    );

    assert!(app.host.run_command("reply"));
    app.frames(30);
    assert_eq!(app.text("label"), "done");
    assert_eq!(app.opacity("word"), 1.);
    assert!(!app.wants_frame());
}
