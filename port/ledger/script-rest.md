# script-rest

`crates/zgx-script` except script-node's files: `src/value.rs`, `src/anim.rs`, `src/anime/*`, `src/interrupt.rs`,
`src/timers.rs`, `src/io.rs`, `src/file_events.rs`, `src/theme.rs`, `src/sorted.rs`, `src/motion.rs`, `types/*`, tests and
examples. All 183 conflicts are resolved. Nothing has been compiled or run (the brief's rule for this stage).

81 fork commits touch these files: 77 kept (5 of them partly on upstream's mechanism, marked *partly upstream*),
4 upstream already has, 0 dropped. Parts of kept commits that went are in section 2.

Not finished: `types/zgx.d.luau` still has to be generated from `zgx.d.luau.in`, which needs the crate to compile
(section 3, whoever builds first).

## 1. Kept

| Commit | What it does | Where it lives now |
| --- | --- | --- |
| bf7297bef | Controls lab | `examples/controls_lab*`, `tests/controls_lab.rs` |
| f9baf3e1e | Quick Ask, sidebar and other demo windows | `examples/{quick_ask,sidebar_pip}*` and their tests |
| 7f3caf90b | Navbar lab, types for what Ask relies on | `examples/navbar_lab*`, `zgx.d.luau.in` |
| c7057d7e4 | `ui.native` | type in `zgx.d.luau.in`, tests in `tests/ui.rs` |
| 6755f6b7b | `ask_ui`, the runner for Ask's Luau | `examples/ask_ui.rs` |
| bac6e2de4 | Ask UI snapshot runner | `tests/ask_ui_snapshots.rs` |
| d279ea24c | `inert`, `keep_focus`, skippable design lint | `Kind::mask`, `checked` (design.rs), `strict`'s `skip` (theme.rs), types, `tests/variants.rs` |
| 345c264c8 | The snapshot runner prints layout | `tests/ask_ui_snapshots.rs` |
| e8f4e2727 | Labs in milliseconds | lab examples |
| a444c7572 | Focus asked in a handler survives | navbar lab's `navbar.luau` |
| 7bc39bc2d | A press through a child keeps the pointer; labs pass | `tests/app_api.rs`, lab tests |
| c10245ed2 | Snapshots on the device pixel grid | `tests/ask_ui_snapshots.rs` |
| 12cf55a1e | Rename to zgx | our names in examples, tests, types |
| 36a7196e6 | `on_aux_click` | upstream has it: `zgx.d.luau.in`; our test stays in `tests/ui.rs` |
| 0f14d0321 | A hidden presence's box lets the pointer through | our test in `tests/ui.rs` (the code: script-node) |
| 210b37ae1 | `push_history`, `on_history` | types, `tests/input_hints.rs` |
| d897d3719 | `on_bounds`, `drag_when`, moved rows slide from where they showed | `shown_at` (motion.rs), types, `tests/layout_motion.rs` |
| 6d010d5e3 | A layout box follows one easing inside it | our test in `tests/regions.rs`, renamed (section 2) |
| 3723379b4 | A slow host action is off the handler's clock | our test in `tests/script.rs` |
| a16e040f1 | The monitor attaches to a process tree | upstream has it: `tests/monitor_example.rs` |
| 0291d64f8 | Shell chrome benchmark | `examples/chrome_bench.rs` |
| 3e22806ca | Omnibox and agents drivers, navbar benchmark | `examples/{agents_flow,navbar_flow,navbar_bench}.rs` |
| 736008b81 | `ui.trackpad` | type, `tests/ui.rs` |
| df223886f | Window buttons hidden and moved | `examples/ask_ui.rs` |
| dce2ec6fc | `chrome_bench` counts instructions on macOS only | `examples/chrome_bench.rs` |
| 528c290bc | `FileEvents` is public and says whether it watches everything | `watch(..) -> bool`, `complete` (file_events.rs); *partly upstream*: the FSEvents code is upstream's |
| 20c9cf8ae | `ui.window_snapshot`, shader fills that sample an image | `install` (io.rs), types |
| b11c44528 | `caret_glide` | type |
| 300cbe941 | Span `active`, dashed underlines | types |
| 0d7a24c55 | `underline_color` | upstream has it: `zgx.d.luau.in` |
| b46336ae8 | The runner fetches from loopback | `examples/ask_ui.rs` |
| 3e224f61e | A map's fields set in the old order | `raw_table` (value.rs); *partly upstream*: `find_key` is upstream's |
| 9174e8fe2 | The same change, committed twice | as above; *partly upstream* |
| 3b10f556f | Dashboard rows in one pass | `examples/dashboard` |
| 49eb2260c | The same change, committed twice | as above |
| 643290a60 | Mail search in Rust | `examples/mail` |
| a13f07fdf | The same change, committed twice | as above |
| 5b2fc8a26 | The memory watch collects in steps a beat apart | `check`, `GC_SPACING` (interrupt.rs), `examples/frame_spikes.rs` |
| 7287a9cfd | The same change, committed twice | as above |
| 6b110d9c9 | Next alarm halfway to the limit | `collect_at` (interrupt.rs) |
| c936e644e | The same fix, written twice | as above |
| ed65489be | Writes that move no key leave the sorted order alone | `update(.., keys_are_ordered)` (sorted.rs) |
| c45a23716 | Loops that paint nothing wait unseen | `paint_only`, `unseen_loop` (anime/engine.rs), `tests/anime.rs` |
| ba9310d28 | Bytecode kept on disk | our test in `tests/bundle.rs` |
| 036943a4b | A batch's theme writes publish once | theme.rs, `tests/theme.rs` |
| ac4370159 | Timers hold while the host is out of sight | `gate`, `set_paused` (timers.rs), `tests/state.rs` |
| 4eb52a2d0 | `backdrop_fade` | type |
| 24e19cc6e | A stalled frame advances animations by one frame | `LAG_MS`, `LAG_STEP_MS` (anime/engine.rs) |
| 6363bcec7 | Only one stalled frame in a row is absorbed | anime/engine.rs |
| 8ffb24cd8 | `el:composing()` | type |
| 0a53bf1ae | `on_composing` | type |
| 81a406727 | `secondary_passes` | type |
| 195e799cb | Scripts compiled ahead | ahead.rs |
| 361f7a83d | Loops out of sight wait for the scene to change | `run_loop` (anim.rs), `wait_unseen` (anime/engine.rs), `tests/sweep.rs` |
| c5dae984c | `on_release` with `cancelled` | type |
| 20503cdf3 | Snapshots in another language and right to left | `tests/ask_ui_snapshots.rs` |
| a9202bf39 | A tween of no time follows its state at once | anim.rs, `tests/script.rs` |
| 23c50c046 | A computed returning functions keeps the rest | `without_functions` (value.rs), `tests/large_data.rs` |
| 6373d7947 | `aria_hidden` follows a state or function | type |
| 76aec7ca0 | Only a list's new rows are searched | `has_element` skips held parts (value.rs) |
| 436802901 | Rows far outside the window go straight to their places | motion.rs, `tests/layout_motion.rs` |
| 63408e314 | A table given back is known by its address | `HeldParts`, `Part` (value.rs); *partly upstream*: the sweeps and weighing are upstream's, the hasher is `FxHashMap` |
| 43b12feb8 | One call for an array of records | *partly upstream*: `plain_records_table` is gone, upstream's plain record path does it |
| 5ecc6b473 | Key-interned path for shared plain records | `raw_shared_plain_records` (value.rs) |
| 5cae775d4 | Its closure's lifetime | the same function |
| 450b198c7 | The monitor lists a process's tabs | `tests/monitor_example.rs` |
| 396c201f3 | Luau's garbage growth capped at 32 MiB | `MAX_GC_GROWTH` (interrupt.rs) |
| 27a9654de | That path files its list in the cache's one table | value.rs |
| 8355e0a2b | Animations, scroll links and draggables hold their script weakly | upstream has it (23ab3ab19): anime/{api,scroll,draggable}.rs |
| c922858c5 | Linux: a theme scope's font is the family it names | theme.rs |
| 1e84272c1 | `el:set_layer_shader()` | type |
| f811b680a | Repeated module lookups off the frame path | our test in `tests/script.rs` |
| 7f5524bfe | 120 Hz pacing, `state:patch`, reactive loops | value.rs, anim.rs |
| 5c6219b87 | Orphaned clips let go of what they own | the retains after a reload (anime/engine.rs) |
| 6b7558d4e | Hidden loops park | `unseen`, `run_loop` (anim.rs), `all_unseen` (anime/engine.rs) |
| f0dcb96f0 | Passive timers sleep off the display link | `passive_wait_ms`, `passive_timer_wait`, `sleep_passive` (anime/engine.rs) |
| ab7b91890 | A button that shrinks takes the click at its edge | our test in `tests/ui.rs` |
| a9ee1c396 | Blurs ramp from chosen sides | types, `tests/progressive_blur.rs`, `tests/ui/main.rs` |
| 644ae7db1 | Ramp fidelity test | `tests/progressive_blur.rs` |
| 6597e270c | An animation begun while the engine sleeps starts at its start | `State.slept` (anime/engine.rs), `tests/anime.rs` |
| 1f1948ad8 | Patterns leave multibyte characters whole on macOS | ctype.rs |

Not in the count: 18 merge commits. The commits they brought in are listed above. Four of them also resolved conflicts in
this crate (9c502894c, 8eca034bc, 99bc28e4d, ae836c4e3). What they settled was part of the fork's side I merged from, but I
didn't check those resolutions one by one.

## 2. Choices

Where something is lost or behaves differently:

- **Unseen loops ask for no frame at all (ours).** Upstream looks again four times a second (`UNSEEN_RATE`, removed).
  Four expectations in upstream's part of `tests/anime.rs` went from `Some(4.)` to `None` for this. If a scene shows a
  loop again without `scene::changes()` moving, the loop stays still.
- **An animation's first frame moves it 16.7 ms at most (upstream's `FIRST_STEP`)**, except a clip the engine slept on.
  This sits beside our lag smoothing.
- **`plain_records_table`, `WordHasher` and `WordMap` are gone**, for upstream's equivalents.
- **`FileEvents::watch` counts a file that doesn't exist yet as watched**, because upstream watches its folder. Our test
  `incomplete_watches_are_reported_and_can_be_retried` expected the opposite, so `a_file_still_to_be_made_is_watched`
  replaces it. `false` now only means the system gave no stream. Ask uses `FileEvents` nowhere.
- **Plugin capability checks in io.rs, and the plugin tests, are gone** with upstream's plugin API.
- **A `TestApp`'s time moves with its frames (upstream).** Our tests and examples that slept and then called `settle()`
  now call `skip_frames(n)`: `tests/state.rs`, `tests/anime.rs`, `chrome_bench`, `navbar_bench`, `navbar_flow`,
  `agents_flow`. The engine's timer sleeps follow the same clock (`use_test_clock`, called in testing.rs). Benchmark
  numbers taken before and after the port are not strictly comparable.

Other test changes:

- `tests/regions.rs`: both sides had `a_layout_box_follows_one_easing_inside_it`. Ours is now
  `a_layout_box_cuts_nothing_while_one_inside_it_eases`, with the same expectations.
- `interrupt.rs`: in upstream's `without_a_large_heap_goal_the_collector_keeps_luaus`, one assertion became
  `!alarm_tightens`, because our 32 MiB growth cap lands on the same number as upstream's tightening line. Our
  `the_memory_alarm_collects_in_steps` uses the new `install` and `publish`; what it expects is unchanged.
- `tests/script.rs`, `examples/frame_spikes.rs`: limits are `Option`s and set by the host.

## 3. Needs from others

### Whoever builds first

- `ZGX_BLESS=1 cargo test -p zgx-script --test tooling types::` writes `types/zgx.d.luau`. The file now holds upstream's
  side of its 93 conflicts plus what merged by itself, so until then `definitions_are_written_out_from_their_source`
  and the typed-props tests fail, and Ask's Luau is checked against wrong types.

### core-scene

`crates/zgx/src/scene.rs` still has conflict markers on this branch. Keep:

- `pub fn changes() -> u64` and `pub fn changed_since(since: u64) -> impl Future<Output = ()>`
- `Scene::{layout_visible(NodeId) -> bool, visible_bounds(NodeId) -> Option<Rect>, popups() -> &[NodeId], plays_loops() -> bool,
  snap_once(&mut self, NodeId), effects, ancestors}`. For `visible_bounds` (line 5930) either side works here.
- `changes()` must move when a node is shown, hidden, faded, moved or resized, or a parked loop never resumes.

### Theme

- `crates/zgx/src/theme/scope.rs`: keep upstream's `declare_inputs` (about line 1075) as well as our `declare_many`.

### script-node

Nothing: every item in its list for this area exists.

### Ask, Rust

`Value::{Str, List, Map}` now hold zgx's `Str`, `List` and `Map`. A map's entries are `Field(Str, Value)`, not pairs.

| Before | Now |
| --- | --- |
| `fields.iter().map(\|(k, v)\| ..)` on a `Value::Map` | `fields.iter().map(\|Field(k, v)\| ..)` |
| `Vec<(Rc<str>, Value)>` then `Value::Map(v.into())` | `Vec<(Str, Value)>`, same `.into()`; or `Value::record(v)`, which also sorts |
| `Rc::<str>::from(k)` as a key | `Str::from(k)` |
| `Value::Str(Rc::from(s))`, `Value::Str(rc_str)` | `Value::Str(s.into())`, or `Value::from(s)` |
| `Value::List(Rc::from([]))`, `Value::List(Rc::new([]))` | `Value::List(List::default())` |
| `Value::Map(Rc::from([..]))` | `Value::Map([(Str, Value); N].into())`; empty: `Map::default()` |
| `Value::List(Rc::from(vec))` | `Value::List(vec.into())` |
| `Rc::ptr_eq(a, b)` on lists or maps | `Slice::ptr_eq(a, b)` |
| `entries.iter().cloned().collect::<Vec<(Rc<str>, Value)>>()` | `Vec<Field>`; push `Field("free".into(), v)` |

Unchanged: `Value::Str(x.into())`, `&**s == "text"`, `s.to_string()`, `Value::List(vec.into())`, `list.iter()`, `.field()`,
`.as_f64()`, `Value::record`. `Rc<str>` to `Str` and back copies the text, so key caches must hold `Str`.

Places in `origin/canary` that need it (found by search, so the compiler may find more):

- `src/shell/bridge.rs`: 25 and 50 (`KEYS` and `key`, make them `Str`), 61, 9809, 9823, 10394, 10503, 10658, 10714, 10740
- `src/shell/onboarding.rs`: 296, 577, 1344, 1350, 2478 to 2488, 2594, 2647, 2729, 3249, 3505 to 3509
- `src/shell/onboarding/linux.rs:213`, `src/shell/onboarding/win.rs:386`
- `src/shell/import.rs`: 478, 2275, 2365. `src/l10n.rs`: 455 to 482
- `src/shell/`: `agent_previews.rs:192`, `component_images.rs:438`, `context_awareness.rs:512`, `dictation.rs:68`,
  `download_previews.rs:451` and `:483`, `model_offers.rs:55`, `script_errors.rs:59`, `tab_pictures.rs:262`
- `src/bin/ask-monitor-windows/main.rs`: 63, 65, 140 to 144, 193 to 196, 234, 274, 320
- Tests and tools: `src/shell/bridge/stream_tests.rs:92` and `:472`, `crates/ask-ui-bench/src/main.rs:207`,
  `scripts/bench-sidebar-rework.rs:31`, `ui/scratch/sidebar_pad/pointer.rs:126`

Also `Value::Folded` can stand for a list (Markdown's parsed blocks that grow as they stream). Ask's `json()` functions
turn an unknown kind into `null` (`bridge.rs:9811`). If a script ever hands those blocks to the host, read them with
`value.items()`. I found no place that does.

`tests/omnibox_tabs.rs:23` (400 ms) and `crates/ask-ui-bench/src/main.rs:651` sleep on the wall clock for a `TestApp`'s
timers. They need `skip_frames` (or `wait_until`) instead.

### Ask, Luau

- Nothing in this area has to change. Every `ui.*` and `anime.*` function `origin/canary:ui` calls still exists (checked by
  name, not by running), and durations are still milliseconds. The timer fixes are in script-node's ledger.
- Optional: the casts for `on_composing` in `ui/features/settings/components.luau:691`, `ui/kit/dialog.luau:267` and
  `ui/kit/field.luau` are no longer needed, since the type has it.

## 4. To test

Most likely first.

1. Spinners, shimmer and other loops: hide them (close the panel, switch tab, collapse the section), show them again.
   They must move at once. Watch loops inside popups and menus.
2. A window left alone with only hidden loops or a waiting timer uses no CPU or GPU.
3. Tooltips, toasts and delayed closes (`anime.createTimer`) come on time, also after the window sat idle.
4. An animation started after a pause begins at its start, without a jump. During a heavy load it slows, not skips.
5. Long chats and big lists: rows update, keep their state and don't flicker (the table cache in value.rs).
6. Memory over an hour of use: no steady growth, no regular hitch from collection.
7. Reorder tabs, bookmarks and sidebar rows: they slide, and rows far off screen don't.
8. Switch theme and mode: one change, no flash of the old colours. Settings' theme swipe.
9. Drop files on the composer, paste files and images, pick a file, take a window snapshot (Handle).
10. History, downloads and other sorted or filtered lists keep the right order as rows change.
11. Hide the window for a minute: `ui.every` and `ui.after` hold, then go on.
12. Reduce motion on: things land at once.
13. Save a `.luau` file: animations restart once and old ones stop.
14. A script error over budget still says `script exceeded its time budget`.

## 5. Unsure

- **Nothing was type-checked.** The likeliest errors are in value.rs and anime/engine.rs, where the two sides were
  interleaved by hand.
- `interrupt.rs`, tests: four upstream tests may expect one check to do a full collection, while ours takes several
  checks 8 ms apart: `wasm_memory_alarm_bypasses_time_budget_stride_without_losing_pacing`,
  `suspend_and_restore_time_alarm_preserve_pending_memory_hook`,
  `memory_alarm_and_large_heap_goal_work_without_a_watchdog`, `the_interrupt_is_set_by_the_memory_alarm`.
- `interrupt.rs:200`: with a large-heap goal set, the tightening alarm wins a tie at 32 MiB.
- `value.rs`: tests that count conversions (`tests/converted_with_collection.rs`, `list_key_field.rs`, `streaming.rs`,
  `sweep.rs`) were written for one cache each, and the merged one may count differently. Read the counts before
  changing an expectation.
- `anime/engine.rs`: upstream has the macOS compositor play some loops ("baked"). Those are left out of our sleeping
  (`Clip::ticks`), so an engine with only baked loops should sleep. The two have never run together.
- `anime/engine.rs`, `sleep_passive`: with a test's clock the sleep ends only on frames, so a test that waits on the
  wall clock for `anime.createTimer` hangs or fails.
- `timers.rs`: a paused `ui.every` finishes its current sleep, then waits. On resume it fires at once, as in the fork.
