//! What owns a cleanup, a timer or an effect a script makes: the innermost
//! of the build it is made in and the effect or computed running. An
//! effect's run owns what it makes until its next run, as a React effect's
//! cleanup runs between runs; content a `ui.presence` swaps out takes its
//! effects, and what they made, with it. A module's top level is its
//! script's, whatever required it first.
mod common;

use common::Harness;
use zgx_script::ScriptHost;

/// An app of `files` in a directory of its own.
fn app(name: &str, files: &[(&str, &str)]) -> Harness {
    let dir = common::temp_dir(&format!("ownership-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, code) in files {
        std::fs::write(dir.join(file), code).unwrap();
    }
    Harness::new(|runtime| ScriptHost::new(runtime, dir.join("app.luau")))
}

/// A cleanup made in an effect runs before the effect runs again, and when
/// what holds the effect goes: here a `ui.presence` swapping its content.
#[test]
fn an_effects_cleanup_runs_between_runs_and_when_presence_swaps_it_out() {
    let mut h = Harness::inline(
        r##"local tab = ui.state("tab", "a")
        local tick = ui.state("tick", 0)
        local cleaned = ui.state("cleaned", "")
        return ui.column {
            ui.presence(tab, function(v)
                ui.effect(function()
                    local n = tick:get()
                    ui.on_cleanup(function() cleaned:set(cleaned:peek() .. v .. n .. " ") end)
                end)
                return ui.text { v, id = v }
            end),
            ui.button { id = "tick", w = 10, h = 10, on_click = function() tick:set(tick:peek() + 1) end },
            ui.button { id = "swap", w = 10, h = 10, on_click = ui.set(tab, "b") },
            ui.text { id = "cleaned", "{cleaned}" },
        }"##,
    );
    assert_eq!(h.text("cleaned"), "");
    h.click("tick");
    h.frames(2);
    assert_eq!(
        h.text("cleaned"),
        "a0 ",
        "the last run's cleanup, before the next"
    );
    h.click("tick");
    h.frames(2);
    assert_eq!(h.text("cleaned"), "a0 a1 ");
    h.click("swap");
    h.frames(2);
    assert_eq!(
        h.text("cleaned"),
        "a0 a1 a2 ",
        "the content swapped out takes it"
    );
}

/// A timer made in a computed is its run's: it fires unless the computed
/// runs again first, which stops it and starts its next run's. A computed
/// is a derivation, as React's `useMemo` is; what it starts lasts a run.
#[test]
fn a_timer_made_in_a_computed_lasts_until_its_next_run() {
    let mut h = Harness::inline(
        r##"local input = ui.state("input", 1)
        local fired = ui.state("fired", "")
        local doubled = ui.computed(function()
            local n = input:get()
            ui.after(30, function() fired:set(fired:peek() .. n .. " ") end)
            return n * 2
        end)
        return ui.column {
            ui.text { id = "doubled", function() return tostring(doubled:get()) end },
            ui.button { id = "two", w = 10, h = 10, on_click = ui.set(input, 2) },
            ui.text { id = "fired", "{fired}" },
        }"##,
    );
    // Changed at once: the first run's timer stops, the second's fires.
    h.click("two");
    assert!(h.wait_until(|app| app.text("fired") == "2 "));
    std::thread::sleep(std::time::Duration::from_millis(60));
    h.frames(2);
    assert_eq!(h.text("fired"), "2 ", "the first run's never fired");
}

/// A timer made in a handler, at no scope, fires as ever however many have
/// ended before it, and stopping one still stops it.
#[test]
fn timers_made_in_handlers_fire_and_stop_as_those_before_them_go() {
    let mut h = Harness::inline(
        r##"local fired = ui.state("fired", 0)
        local stopped = ui.state("stopped", 0)
        local function burst()
            for _ = 1, 40 do
                ui.after(0, function() fired:set(fired:peek() + 1) end)
            end
            local stop = ui.after(20, function() stopped:set(stopped:peek() + 1) end)
            stop()
        end
        return ui.column {
            ui.button { id = "burst", w = 10, h = 10, on_click = burst },
            ui.text { id = "fired", "{fired}" },
            ui.text { id = "stopped", "{stopped}" },
        }"##,
    );
    for round in 1..=5 {
        h.click("burst");
        let want = (round * 40).to_string();
        assert!(
            h.wait_until(|app| app.text("fired") == want),
            "round {round}: {}",
            h.text("fired")
        );
    }
    std::thread::sleep(std::time::Duration::from_millis(40));
    h.frames(2);
    assert_eq!(h.text("stopped"), "0");
}

/// A module runs once and is shared, so its timers aren't those of the
/// effect that required it first, which would stop them as it ran again;
/// nor does that effect follow what the module read as it loaded.
#[test]
fn a_module_first_required_in_an_effect_keeps_its_timers_as_the_effect_reruns() {
    let mut h = app(
        "effect",
        &[
            (
                "clock.luau",
                r##"local seen = ui.shared("seen", 0)
                local M = { ticks = ui.state("ticks", 0), cleaned = ui.state("cleaned", 0) }
                seen:get()
                ui.every(5, function() M.ticks:set(M.ticks:peek() + 1) end)
                ui.on_cleanup(function() M.cleaned:set(1) end)
                return M"##,
            ),
            (
                "app.luau",
                r##"local tick = ui.state("tick", 0)
                local seen = ui.shared("seen", 0)
                local runs = ui.state("runs", 0)
                local ticks = ui.state("ticks", 0)
                local cleaned = ui.state("cleaned", 0)
                ui.effect(function()
                    tick:get()
                    runs:set(runs:peek() + 1)
                    local clock = require("./clock")
                    ui.effect(function() ticks:set(clock.ticks:get()) end)
                    ui.effect(function() cleaned:set(clock.cleaned:get()) end)
                end)
                return ui.column {
                    ui.button { id = "again", w = 10, h = 10, on_click = function() tick:set(tick:peek() + 1) end },
                    ui.button { id = "see", w = 10, h = 10, on_click = function() seen:set(seen:peek() + 1) end },
                    ui.text { id = "runs", "{runs}" },
                    ui.text { id = "ticks", "{ticks}" },
                    ui.text { id = "cleaned", "{cleaned}" },
                }"##,
            ),
        ],
    );
    let ticks = |h: &mut Harness| h.text("ticks").parse::<u32>().unwrap();
    assert!(h.wait_until(|app| app.text("ticks") != "0"), "it ticks");
    h.click("again");
    h.frames(2);
    assert_eq!(h.text("runs"), "2", "the effect ran again");
    // What was due as it ran again may still show: well past that.
    let before = ticks(&mut h);
    assert!(
        h.wait_until(|app| app.text("ticks").parse::<u32>().unwrap() > before + 3),
        "still at {before}: its timer stopped with the effect's run"
    );
    assert_eq!(h.text("cleaned"), "0", "nor did its cleanup run");
    h.click("see");
    h.frames(2);
    assert_eq!(
        h.text("runs"),
        "2",
        "what the module read isn't the effect's"
    );
}

/// So with a component: what the module made outlives the instance that
/// required it first. Its `ui.on_mount` runs as that one mounts.
#[test]
fn a_module_first_required_in_a_component_outlives_it() {
    let mut h = app(
        "component",
        &[
            (
                "clock.luau",
                r##"local ticks = ui.shared("ticks", 0)
                local mounted = ui.shared("mounted", 0)
                ui.every(5, function() ticks:set(ticks:peek() + 1) end)
                ui.on_mount(function() mounted:set(mounted:peek() + 1) end)
                return { label = "shown" }"##,
            ),
            (
                "app.luau",
                r##"local open = ui.state("open", false)
                local ticks = ui.shared("ticks", 0)
                local mounted = ui.shared("mounted", 0)
                local Panel = ui.component(function()
                    return ui.text { id = "panel", require("./clock").label }
                end)
                return ui.column {
                    ui.button { id = "toggle", w = 10, h = 10, on_click = ui.toggle(open) },
                    ui.show(open, function() return Panel {} end),
                    ui.text { id = "ticks", "{ticks}" },
                    ui.text { id = "mounted", "{mounted}" },
                }"##,
            ),
        ],
    );
    let ticks = |h: &mut Harness| h.text("ticks").parse::<u32>().unwrap();
    h.click("toggle");
    h.frames(2);
    assert_eq!(h.text("panel"), "shown");
    assert_eq!(h.text("mounted"), "1");
    h.click("toggle");
    h.frames(2);
    let before = ticks(&mut h);
    assert!(
        h.wait_until(|app| app.text("ticks").parse::<u32>().unwrap() > before + 3),
        "still at {before}: its timer went with the component"
    );
    h.click("toggle");
    h.frames(2);
    assert_eq!(h.text("panel"), "shown");
    assert_eq!(h.text("mounted"), "1", "the module ran once");
}
