# script-node

`crates/zgx-script`: `Cargo.toml`, `src/driver.rs`, `src/element.rs`, `src/lib.rs`, `src/lint.rs`, `src/lower.rs`,
`src/node.rs`. All 126 conflicts are resolved. Nothing has been compiled or run (the brief's rule for this stage).

58 fork commits touch these files: 52 kept (6 of them partly on upstream's mechanism, marked *partly upstream*),
6 upstream already has, 0 dropped.

## 1. Kept

| Commit | What it does | Where it lives now |
| --- | --- | --- |
| 7f3caf90b | Navbar lab, engine behaviour Ask relies on | `keep_focus` sets `KEEPS_FOCUS` in `press_flags` (node.rs), lowered in lower.rs to `focus_on_press(false)`; element `focus` in element.rs |
| c7057d7e4 | `ui.native`, host-provided native views | `Kind::Native` (node.rs), `Lowering.natives` and `native_view_when` (lower.rs), `Natives`, `native`, `remove_native` (lib.rs) |
| bac6e2de4 | Drags arm before press handlers capture; snapshot runner | `with_drag` before `with_events` in `styled_rest` (lower.rs; upstream has them the other way round); test entries in Cargo.toml |
| d279ea24c | `inert`, `keep_focus`, skippable design lint | `NodeRare.inert` (node.rs), `inert_when` (lower.rs), `Warnings.design_skip` (lib.rs) |
| a444c7572 | Focus or selection asked in a handler survives the event's default action | `again`, `select_and_keep`, `FOCUS_ASKED`, `SELECT_ASKED` (element.rs) |
| 48781cfe6 | Work deferred outside an event waits for its batch or flush | `again` (element.rs) |
| 7bc39bc2d | A press through a child keeps the pointer; labs pass | `event.capture_pointer_on_move()` in `with_events` (lower.rs) |
| 12cf55a1e | Rename to zgx | our remaining names in all files |
| 36a7196e6 | `on_aux_click` | upstream has it: `RareEvents.aux_click` (node.rs), `with_events` (lower.rs) |
| 0f14d0321 | A hidden presence's box lets the pointer through | upstream has it (9337b5eed): `cell().pointer_events_when(showing).hollow()` (lower.rs) |
| 210b37ae1 | `push_history`, `on_history` | element.rs; `CodeProps.on_history` (node.rs), lower.rs |
| d897d3719 | `on_bounds`, `drag_when`, moved rows slide | `Drags.drag_when` (node.rs); `observe_bounds`, `on_drag_gated`, `LiveBox` (lower.rs) |
| 6d010d5e3 | Menus change in place, one easing inside a layout box, sideways jitter | *partly upstream*: our `EASING` list became upstream's `LiveBox` (lower.rs) |
| a49daa13e | `on_files_hover`, `on_files_drop` | `Drags.files_hover`, `files_drop` (node.rs), `with_drag` (lower.rs) |
| 3723379b4 | A slow host action is off the handler's clock | `ui.invoke`, `ui.call_sync` in `vm.off_clock` (node.rs), inside upstream's `crate::calling` |
| 95196b7a1 | A sized presence is an overlay; layout ignores rounding | `cell()` is an `overlay()` (lower.rs); *partly upstream*: the rounding is `EASED_SIZE_NOISE`, same 0.01 |
| 736008b81 | Trackpad phase | `ui.trackpad` (node.rs), `NOT_ELEMENTS` (lint.rs) |
| dce2ec6fc | `chrome_bench` needs `inspect` | Cargo.toml |
| 528c290bc | `FileEvents` | exports in lib.rs, Cargo.toml |
| 20c9cf8ae | Window snapshot, shader fills that sample an image | `window_snapshot` in the lazy io list (lib.rs), `bg_shader_image` (lower.rs) |
| b11c44528 | `caret_glide` | `CodeProps.caret_glide` (node.rs), lower.rs |
| e270dc98a | A script out of time says its budget and what spent it | `explain_budget`, `CallStats`, `OUT_OF_TIME` and its test (lib.rs) |
| 300cbe941 | Links light with a rounded fill; dashed underlines | span `active`, `keys.at` (node.rs, lower.rs); *partly upstream*: dashed is `underline_style = Dashed` |
| 0d7a24c55 | `underline_color` | upstream has it: `Span` (node.rs), `lower_rich` (lower.rs) |
| 3e224f61e | Children list sized up front | upstream has it: `fill_from` (node.rs) |
| 9174e8fe2 | The same change, committed twice | upstream has it: `fill_from` (node.rs) |
| ba9310d28 | Bytecode kept on disk | `bytecode_cache`, `bytecode_cached` (lib.rs) |
| d924f3e20 | Lint off the reload path | `LintJob`, `poll_lint`, `finish_lint`, `linted` (lib.rs) |
| ac4370159 | Timers hold while the host is out of sight | `set_timers_paused` (lib.rs) |
| cef5ab417 | A builder's wrong return is named by where it is defined | upstream has it, in its own words: `built(vm, result, low, role, f)` (lower.rs) |
| 4eb52a2d0 | `backdrop_fade` | `Ty::BlurFade` (node.rs), `BackdropFade` in `apply` (lower.rs) |
| 2a8402ab7 | Empty `src` draws nothing | *partly upstream*: images are upstream's, svg is ours in `load_svg` (lower.rs) |
| c6134d3e8 | `ZGX_PROFILE` reports slow modules | module loader (lib.rs) |
| 8ffb24cd8 | `composing()` | element.rs |
| 95f25f41d | `stretch` | `Kind::Scroll` (node.rs), `report_stretch` (lower.rs) |
| 0a53bf1ae | `on_composing`; blur hears the composed text | node.rs; `editor.finish_composition()` before the blur handler (lower.rs) |
| 81a406727 | `secondary_passes` | `SECONDARY_PASSES` in `press_flags` (node.rs), lower.rs |
| 195e799cb | Shaders and scripts compiled ahead | `precompiled`, `ahead::take` (lib.rs); `FillShader::layer` and `declare_layer_shader` (node.rs) |
| c5dae984c | `on_release` hears a press the platform takes away, `cancelled` | `PointerCancel` arm in `with_events` (lower.rs) |
| 2d4b1de23 | Rich text cheaper to build | `lower_rich` (lower.rs); *partly upstream*: `fn span` (node.rs) is upstream's walk |
| a9202bf39 | A tween of no time follows its state at once | node.rs |
| 23c50c046 | A computed returning functions keeps the rest of its value | `Vm::derived` (lib.rs), `computed_state` (node.rs), `Owned::Computed` (lower.rs) |
| 6373d7947 | `aria_hidden` follows a state or function | `A11y.hidden_when` (node.rs), `accessible_hidden_when` (lower.rs) |
| c03c867bd | An occluded present no longer stops a window drawing | lib.rs |
| ec5cabefc | "Win" in shortcut labels | lower.rs |
| 55c509776 | Waiting names are worked out before they are read | `refresh_names()`, five places (driver.rs) |
| 915542dd7 | What a host needs to relay scripts from another process | `action_names`, `function_names`, `run_action`, `shared_values` (lib.rs) |
| 096952176 | `ScriptHost::on_image` | lib.rs |
| a29880e0c | `ScriptHost::shared_signals` | lib.rs |
| 4e009aca2 | `age_ms` on wheel events | `with_events` (lower.rs) |
| 8b7767d65 | `view_unmounted` | `view_unmounted`, `view_mounting` (lib.rs) |
| 1e84272c1 | `set_layer_shader` | element.rs |
| f37122c86 | `run_function` | lib.rs |
| f811b680a | Repeated module lookups off the frame path | `Require.requests`, `Require.cache` (lib.rs) |
| 7f5524bfe | 120 Hz pacing, reactive loops | `LastPass` fast paths, the loop's `target` handle (lower.rs) |
| b80971e13 | Faster cold load | `read_stamps`, `read_stamped`, `code_stamped`, `stamps_from` (lib.rs); *partly upstream*: `CanonicalCache` became `real_paths` |
| a9ee1c396 | Backdrop blurs ramp from chosen sides | `blur_side`, `blur_fade_map` (node.rs) |
| 1f1948ad8 | Patterns leave multibyte characters whole on macOS | `ctype::keep_ascii()` (lib.rs) |

## 2. Choices

- **A timer made in an effect dies when the effect reruns (upstream).** Since cac3cfed5, `ui.after`, `ui.every` and
  `ui.on_cleanup` made in a `ui.effect` or `ui.computed` run belong to that run. In the fork they belonged to what was
  being built, or to the script. Upstream did it on purpose, documents it and tests it (`tests/ownership.rs`), and no
  Ask commit names a bug the other way, so the brief's rule gives it to upstream. Ask's Luau must change: section 3.
- **No time or memory limit unless the host sets one (upstream).** The fork's defaults were 1 GiB, 500 ms to load and
  50 ms a call. The budget itself works as before when set.
- **The plugin API is gone (upstream)**: `plugin`, `plugins`, `set_plugins`, `grant`, `expose_action`, `expose_shared`.
  Ask's Rust and Luau use none of it.
- **`underline = "dashed"` with `strike` no longer dashes the strikethrough.** Ask's two uses have no strike.
- **Our `EASING` list became upstream's `LiveBox`**, which does the same job per box.
- **`fn span` is upstream's.** It reads content and `literal` separately, then walks once; ours did one walk.
- **A builder's wrong return has upstream's wording.**

## 3. Needs from others

### core-widgets

- `compose_drag.rs`: keep upstream's `on_drag_when<T>(self, payload: impl FnMut() -> Option<T>)`. Ours, which had the
  same name, becomes
  `on_drag_gated<T: 'static>(self, when: impl FnMut(f32, f32) -> bool + 'static, payload: impl FnMut() -> Option<T> + 'static) -> Self`.
  It does not exist yet.
- `compose_rich.rs`: a new
  `on_click_handled_at(self, callback: impl FnMut(crate::input::Modifiers, crate::scene::Rect) -> bool + 'static) -> Self`,
  joining our `on_click_at` and upstream's `on_click_handled`. It does not exist yet. Keep `TextSpan::active(bool)`.
- `rich_text.rs`: `LineStyle::Dashed` draws what our `Decoration::dashed` drew (dashes three thicknesses long, two apart).
- Keep: `secondary_passes`, `inert_when`, `report_stretch`, `caret_glide`, `on_history` with `widgets::HistoryDirection`,
  `focus_on_press`, `on_files_drop`, `hollow`, `accessible_hidden_when`, `NodeHandle::{observe_bounds, is_focused,
  has_focus_within, set_layer_shader}`, `EditorHandle::{push_history, finish_composition}`, `Ui::refresh_names`.

### core-scene

- Keep: `FillShader::layer`, `declare_layer_shader`, `Styles::{bg_shader_image, blur_fade}`, `BlurFade`, `BlurSide`,
  `scene::changed_since`, `Scene::layout_visible`, `Trackpad::{of, buffered_motion_age}`, `web_view::native_view_when`,
  `EventCx::capture_pointer_on_move(&mut self)`.

### script-rest

- `anim.rs`: `drive(cx: &mut Context, anim: &Anim, prop: Prop, target: Option<Rc<OnceCell<NodeHandle>>>) -> Signal<f32>`,
  with our parking of a hidden loop in its body. The auto-merge put that body in `drive_from`, which has no `prop` or
  `target`. Keep upstream's `named(&out, anim)`.
- `interrupt.rs`: v0.4.1's `Installed` API (`enter_call`, `exit_call`, `publish`, `publish_if_earlier`,
  `suspend_time_alarm`, `restore_alarm`, `finish_published`, `finish_unbudgeted_call`) with our stepped GC. The error must
  still contain `script exceeded its time budget`: `explain_budget` and Ask's `load_failed.rs` match on it.
- `io.rs`: `install(lua, ui, platform, picked)`, without `clipboard` and `files`, also setting `window_snapshot`.
- `timers.rs`: `Timers::set_paused`. `value.rs`: `without_functions`, `Store::entries`, `convert(value, old)`.
  `theme.rs`: `theme.strict`'s `skip`, `install(lua, ui, dir, packages)`.
- Types (`zgx.d.luau.in`): `keep_focus`, `secondary_passes`, `inert`, `drag_when`, `on_files_hover`, `on_files_drop`,
  `stretch`, `backdrop_fade`, `on_history`, `active`, `caret_glide`, `ui.native`, `ui.trackpad`, `on_bounds`,
  `on_composing`, `age_ms`, `pressed`, `cancelled`, `keys.at`.

### Ask, Luau

Timers made in an effect that reruns. Two fixes cover them: write the state the effect follows inside the timer's
callback rather than before it, or follow a `ui.computed` of the one thing that matters so the effect only reruns when
it changes.

| Where | What breaks | How sure |
| --- | --- | --- |
| `ui/features/composer/input.luau:119` | Inserted text: the field isn't focused, the caret isn't placed | certain |
| `ui/features/composer/model.luau:980` | A prepared request never reaches the composer | certain |
| `ui/features/searchbar/composer.luau:990` | The caret after pasted line breaks are flattened | certain |
| `ui/features/peek/model.luau:129` | The peek's page or card stays hidden (follow `front` in a computed) | certain once `H.peek` changes within 2 s |
| `ui/features/composer/model.luau:1023` | A message the plan refused isn't handed back | if the chat changes within 60 ms |
| `ui/features/settings/look_banner.luau:420` | The banner's sweep is lost while waiting | likely |
| `ui/features/settings/init.luau:377` | Settings screens never warm up (`warmTimer` stays set) | if Settings closes before the first warm-up |
| `ui/features/navbar/agents.luau:637` | An agent line's roll never hands back to the shimmer | only if it reruns with the same text |
| `anywhere.luau:462`, `:562`; `composer/input.luau:73`, `:90`; `searchbar/composer.luau:505`; `settings/crop_photo.luau:317`; `settings/init.luau:249`; `peek/model.luau:216` | See the effect at each | possible |

I read the 49 effects that make a timer directly. Timers made through a helper an effect calls, or in a `ui.computed`,
were not searched for.

### Ask, Rust

- `src/shell/mod.rs:1237` `script_limits()`: `load: Some(Duration::from_secs(30))`, `call: Some(Duration::from_secs(1))`,
  `memory: Some(1 << 30)` to keep the ceiling the old default gave.
- `src/shell/load_failed.rs:48`: `limits.load` is an `Option` in the retry.
- `src/shell/intro.rs:165`, `src/shell/onboarding.rs:1937`, `src/bin/ask-monitor-windows/main.rs:117`: these hosts set
  no limits, so a script that loops there now hangs the app. Give them `.limits(...)`.
- `zgx_script::Value::{Str, List, Map}` hold zgx's own `Str`, `List` and `Map` (of `Field`): 249 lines in `src` match or
  build them, and some won't compile.
- Structs and enums that gained fields or variants (`InputEvent`, `NativeContent`, `WindowOptions`, `trace::Frame`).

## 4. To test

Most likely first.

1. Insert text into the composer from elsewhere, and open a chat with a prepared request: text, focus and caret.
2. Open a peek: the card and its page fade in.
3. Rows that are both pressable and draggable (tabs, bookmarks): a click clicks, a drag drags.
4. Drag a tab out, drop files on the composer, and a drag that waits (`drag_when`).
5. `ui.each` and `ui.list` rows now stretch across, and so does a script's root: lists, menus, sidebars.
6. Scroll views inside `ui.show`, `ui.switch` or `ui.presence` fill their parent instead of being 320 points tall.
7. A handler that calls `focus()` or sets a selection keeps it after the click (navbar, composer, rename fields).
8. Menus and buttons with `keep_focus` leave the text field focused.
9. Web pages in `ui.native`: shown, hidden, resized, behind a blur with `backdrop_fade`.
10. Save a `.luau` file: state stays. A reload that fails now also undoes its state writes.
11. Open and close animations: menus, toasts, sections, rows sliding as they move.
12. Loops (spinners, shimmer) stop while hidden and resume when shown.
13. `local_x`, `local_y` and wheel `dx`, `dy` under the app's zoom: sliders, the colour picker, the crop sheet.
14. Undo in a field after the app sets its value: nothing to undo now.
15. Tab on macOS follows the system's keyboard navigation setting and selects a field's text.
16. Clicking a link in a reply: rounded highlight, position of what opens from it; dashed underlines.
17. Japanese or Chinese input, then a click elsewhere: the composed text is kept.
18. A right-click through a node with `secondary_passes`.
19. A script that loops stops with the message naming its budget, and doesn't hang.
20. Layers with `pointer_events = "none"`, `shadow` lists (first on top now), text baselines.

## 5. Unsure

- **Nothing here was type-checked.** I found and fixed one mismatch by reading (`blur_fade_map`, node.rs:4160, took the
  old map's pairs). Expect more at the first `cargo check`.
- `lower.rs:5364` (`pointer_events`) and the cached path for colours and numbers still call `vm.call::<Value>` rather than
  `vm.derived`, so a computed there that returns functions isn't named as it was. Ask has no such use that I found.
- `lower.rs:4934`: `drive`'s `target` is the node's own handle, made in `styled` and passed to `styled_rest`. If a loop
  never parks or never starts, look here.
- `lower.rs:5437`: upstream runs `with_events` before `with_drag`; ours is the reverse for the press bug. Upstream's own
  drag tests have not been run against this order.
- `lib.rs`: `real_paths` and `read_stamps` are two caches written apart. If a saved file doesn't reload, look here.
- `lib.rs` `LintJob`: the lint thread and upstream's design lint both write warnings; their order may differ from
  upstream's tests.
