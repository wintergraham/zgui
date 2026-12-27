# compile

The joined tree: making it compile, then making zgx's own tests pass.

**State: `cargo check --workspace` passes on macOS** (aarch64, Rust 1.99.0, default features, libraries and binaries) with one warning: `fetch_update` in zgx-desktop `main_thread.rs:100` is deprecated for `try_update`. Tests, examples, benches, other features, Windows and Linux haven't been compiled, and no test has run. All eight areas are in (gpu-rest merged at 839593f05). Fixes up to the last row of section 1 were found by reading, with scripts that compare the merged tree with both parents (section 5); the last is the one error the compiler found.

## 1. Fixes

| Where | What was wrong | Fix |
| --- | --- | --- |
| zgx `i18n` | Ours (`i18n.rs`: `set_localizer`, `tr`) and upstream's (`i18n/mod.rs`: the catalog) are both module `i18n`, declared twice in `lib.rs` | Ours is `i18n/localizer.rs`, exported from upstream's module: `zgx::i18n::{set_localizer, tr}` keep their paths |
| zgx `input.rs` | `pointer` defined twice | Upstream's `pub` one; the bodies are the same |
| zgx `native_view.rs` | `NativeContent::same` defined twice | Upstream's, which also covers `Glass` |
| zgx `tests/layout_automatic_minimum.rs` | `a_truncated_label_shrinks_past_its_longest_word` defined twice | Upstream's, which checks our case and a rich text one |
| zgx-text `text.rs`, `RichDecoration::line_style` | Called `is_dashed`, gone with upstream's `LineStyle::Dashed` | Takes the line's own `line_style`, as upstream |
| zgx-desktop `application.rs`, a Windows test | `WindowManager` literal without `layout_feedback_logged` | Added, `None` |
| zgx-gpu `view_host.rs` (Windows) | `preferred_dx12_adapter` takes our power preference now | `LowPower`: it looks for Direct3D 11's adapter, which `d3d11_frame::first_adapter` always takes by minimum power |
| zgx-script `app_config.rs`, a test | Compared `limits`, a `Cell` since our `set_limits`, with a `Limits` | `.get()` |
| zgx `dom.rs`, `background_css` | The match lacked our `Background::ShadedImage`, a compile error | Writes no CSS for it, as for a shader of the app's own |
| zgx-gpu `lib.rs`, `shown_image` | Upstream's count of the images on screen (`prune_images`) didn't know `Background::ShadedImage`, so its texture could be dropped while shown. No compile error would have said so | Counted, as in zgx's `image_id` |
| zgx-text `text.rs`, `drawn` (Windows) | Nothing called `SwashCache::light_hinted`: upstream's DirectWrite path came in front of where ours tried it, so Geist's horizontal strokes would smear over two rows (ASK-2) | Asked before DirectWrite. It answers only for a font with no hinting of its own |
| zgx-script `lib.rs` `require_module`, `node.rs` `at_top_level` | Asked for by Ask's side: a module first required in an effect or a component had its timers, effects and cleanups owned by it, and lost them as it ran again or went. Upstream's behaviour, not a merge error | Evaluated untracked and outside the current build and effect, so they're the script's |
| zgx-gpu `lib.rs` `prepare_layer_planned` | Our local `shown` (a layer's pixels, ASK-400) hid upstream's parameter `shown`, passed on further down: E0308 | Ours is `pixels` |
| zgx-script `test_runner.rs`, a test | Compared `limits`, a `Cell` since our `set_limits`, with a `Limits`, as in `app_config.rs` | `.get()` |
| zgx `scene_layout.rs`, `compute_retained` | A box in a line taffy lays out was as wide as the unwrapped text of a scroll inside it (zgx-script's mail example: 2,370 points of a window 800 wide). Upstream's unsized scrolls are as large as what they hold (19c01458f), and one asked with no room across, taffy's min-content probe, still answered with that. v0.4.1 with our overlay does the same; its one-cell grid hides it | With no room a box holding such a scroll answers with `automatic_minimum`, as in zgx's own lines |
| zgx-script `element.rs`, `ui.editor.insert_atom`, `undo`, `redo` | After an event, ours puts back the selection a script asked for in it, unless something asked for another. These three move the caret and didn't say so, so an atom's caret ended up before it | They say so (`SELECT_ASKED`) |
| zgx-script `anime/engine.rs`, `passive_timer_wait` | Ours: panicked on a delay too long for a `Duration` | At most `zgx::timer::MAX_SLEEP` at a time |
| zgx `compose_variable.rs` | A list anchored at its end whose rows first came while it had no height didn't follow new rows: ours took only a scroll for leaving it at the end | The first pass with a height judges it too |
| zgx `widgets.rs` `prepare_frame_once`, `has_pending_frame_work` | Layout held unsettled still ran after-layout callbacks (ours), and a reveal waiting for settled layout asks again in each: frames without end | Held, only after-settled callbacks run (a list pinning its scroll), as ours; after-layout ones wait, as upstream, and ask for no frame |
| zgx `text_edit.rs`, `Edit` | Our app steps made every undo step 16 bytes larger | The token is kept where a text's step keeps its selections |
| zgx `platform.rs`, the forwarding probe | Didn't know our `window_snapshot` | Added |
| zgx-script `testing.rs`, `TestApp::frame` | Nothing flushes its scene, so our loops waiting out of sight never woke in a test | `Scene::note_shown` |
| zgx `scene.rs`, `fade_mask` | Ours joins nested fades into one mask, upstream multiplies the inner one and an outer one. Both ran, so an outer fade was applied twice | The inner mask is the node's own (upstream); `outer_fade_mask` joins those further out, so a third is still seen (ours) |
| zgx-gpu `metal_frame.rs`, `context_of` | Contexts were told apart by wgpu's device number, which each context's own instance starts from the same: two could share pipelines of different devices | `new_context`: a number of the process's own |
| zgx-gpu `lib.rs`, `render_once` | A frame drawn whole (another plane, a resize) left the frame kept before it in place and lost its own instances | It lets go of the old one first, as ours |
| vendor/cosmic-text, `font/fallback`, `shape.rs` | A line of Japanese could mix two faces: macOS 26's PingFang draws now but has no kana, and `。` alone took the line's face before Core Text was asked | The line's face is chosen among the region's families that have all of its letters, by nearest weight (a variable face's axis counts); Core Text is asked first where it is there |
| zgx-desktop `text_store.rs`, `focus` (**Windows'** input methods, and tests) | Focus leaving mid-composition typed the text twice: our editor commits it on blur (2f4e667c0), and so did upstream's store | The store lets go of a composition the editor ended |
| zgx-run `audit.rs`, `start` | Our lint runs on a thread and may write the app's types after `audit_app` returned | The audit waits for it |

## 2. Behaviour changed

Against upstream, on Windows: a font with no hinting of its own is light-hinted by swash, not drawn by DirectWrite. That is what ours did. Chrome's contrast still applies to it. A glyph drawn transformed isn't hinted, as before.

Against both parents, everywhere: a required module's top level belongs to its script, whatever required it first (section 1). No upstream test or document says otherwise: `state.md`'s "what owns what" didn't mention modules and now does. `ui.use_state` and `ui.use_context` at a module's top level are now always errors; they worked when a component happened to require the module first. A module's `ui.on_mount` still runs as the component requiring it mounts.

Against upstream, everywhere: a sized `ui.presence` stays the overlay ours made it (95196b7a1), not upstream's one-cell grid. `items` places its content across and `justify` down, as in Ask today; in the grid `items` is down. A grid is also one more taffy layout for every level of nested presences. In a row too narrow for it, a presence keeps its content's width where the grid would shrink below it.

Against ours:

- An unsized scroll is as large as what it holds, up to its line's room. A growing scroll that should start from nothing needs `basis = 0`, as upstream's own examples now have.
- A list anchored at its end follows new rows also when its first rows came before it had a height.
- While layout is held unsettled, after-layout callbacks wait for a settled one.
- `ui.editor.insert_atom`, `undo` and `redo` win over a selection the script set earlier in the same event.
- Edge fades ease as upstream's smoothstep, and one inside another multiplies with it.
- An offscreen target over the size limit is refused, and the renderer keeps its size; ours clamped it.
- Where PingFang lacks a line's letters (kana), Heiti may draw the line.

## 2b. Ask's newer pin, 04ffeee24

Canary's pin moved one commit after the port began; it's merged here. One conflict, `route` in `native_view.rs`.

| Part | Where it is |
| --- | --- |
| **macOS** windows aren't restorable, so AppKit doesn't picture them | `window_place.rs` `place`, as it was. `objc2-app-kit`'s `NSWindowRestoration` feature is added to zgx-desktop: alone, zgx didn't compile without it (in Ask another crate must have turned it on) |
| **macOS** what covers a popup is asked of the window server once per 100 ms and 24 points | `popup_window.rs`, as it was |
| The walk stops at the first hit that takes the pointer | `PlaneSplit::taken`; `boxless` (upstream) is asked in `passes_pointer` |
| A still pointer's route is worked out once | **Upstream has it**, nearly: `Scene::with_hits` keeps the last hit test for the point until the scene changes, so asking again walks no scene. `NativeViews::route`, its kept answer and `try_options_revision` are dropped: they need `options_revision`, which upstream's input state doesn't count. What repeats is a look at the topmost hits' options |

## 3. Tests changed

- `types/zgx.d.luau` is written again from its source: `Props_keep_focus`, `Props_secondary_passes` and `Props_inert` are defined, and every type, field and function of v0.4.1's file is there.
- New in zgx-script `tests/ownership.rs`: `a_module_first_required_in_an_effect_keeps_its_timers_as_the_effect_reruns` and `a_module_first_required_in_a_component_outlives_it`.
- zgx `tests/links.rs`: a link's boxes reach 3 points beside its words and 1 above and below, as our hovered link's fill does (300cbe941). `a_links_fill_moves_none_of_its_boxes` (was `.._ring_..`) looks for our fill, not upstream's outline.
- zgx-script, for what ours does on purpose:
  - `still_tracks::a_list_reordered_up_and_down_..` expects no still track skipped: a row that only moves down has none across.
  - `value::retained_frame_patch_..` expects a hidden loop to ask for no frame, not a slow one.
  - `value::a_filtered_list_gives_back_its_own_rows` (was `.._long_list_..`) and `converted_at_idle`: a list of 128 or more plain records files only itself (5ecc6b473), so its rows come back equal rather than the same, and it adds less to the heap. 9b86e943 has the same code and test.
  - `check::a_reload_writes_the_types_of_the_whole_app` waits for the lint's thread, which writes the file.
  - `errors_say_where::a_computed_value_it_cant_keep_..` expects our warning and no error (23c50c046).
  - `regions::a_presence_box_lays_out_as_an_overlay` and `.._follows_its_room_as_an_overlay_does` (were `.._one_cell_grid..`) compare with `ui.overlay`, for section 2's presence box, and the first also checks where `items` and `justify` put the content.
  - `ui::a_pointer_event_says_where_and_the_keys_held` knows a move's `pressed`.
- New in zgx `tests/layout_box_model.rs`: `a_box_holding_an_unsized_scroll_shrinks_in_a_line_taffy_lays_out`.
- `luau_asserts_follow_debug_assertions` fails only inside an Ask checkout: Ask's `.cargo/config.toml` sets `LUAU_CXXFLAGS=-DNDEBUG` for what is under it. zgx's tests are run with it empty.
- zgx-gpu `tests/direct_write_glyphs.rs` (Windows only): `texts_glyphs_are_direct_writes` expected DirectWrite's glyphs of Geist, which is a font with no hinting of its own. It checks DejaVu Sans, which has instructions, and the new `an_unhinted_fonts_glyphs_are_light_hinted` checks Geist against `light_hinted`. The quarter pixel check stays on DirectWrite's Geist. **Not run: it needs Windows.**
- zgx `tests/rounded_clip.rs`: `a_fade_inside_a_fade_keeps_the_outer_ones_edges` expects two masks, and `a_fade_two_fades_out_still_reaches_what_is_inside` is new.
- zgx-gpu: `effects` counts three passes for a sigma of 4 (a4a8eb0a5: halved, then across and down); `media_limits` expects an oversized offscreen target refused; `text_services` measures our hovered link's fill.
- zgx-gpu `a_window_draws_on_while_a_fill_compiles`: passed or failed by the machine's speed, as our threads compile every shader made (`compile_made_shaders`). They wait while a test holds compiles too, and its shader is its own.
- zgx-desktop, both failing on 9b86e943 by reading as well: `native_ime`'s two tests of late events expect the composed text kept on blur (2f4e667c0); `presentation_retry::tests::occlusion_preserves_..` expects the time an occluded window is asked about again.
- zgx-desktop `titlebar_resize` asks for whole points: a 1x screen, as the VM's, has no half ones.
- One duplicate removed (section 1).

## 4. Open

- Light-hinted against DirectWrite's Geist should be looked at on a Windows screen at 100 to 150%, as gpu-rest suggests.
- Windows with Direct3D 11: GPU views look for the low power adapter, while the Direct3D 12 path may choose the high performance one (`power_preference`). As upstream; not changed.
- gpu-rest expects `translated_hlsl_matches` to fail until `blur.hlsl` and `dxbc/blur_*.dxbc` are made again on Windows with FXC (the `d3d11` feature only).

Closed: `emoji`, `cjk_fallback` and `progressive_blur` are listed, and `warm::gated` exists, both by gpu-rest.

## 5. The check across crates

Over every `.rs` file of `crates/` and `vendor/{accesskit_macos,cosmic-text,wgpu-hal,winit}`, whatever its `cfg`, so Windows' and Linux's too. A hit counts if neither parent has it.

| Checked | Left after the fixes |
| --- | --- |
| Every `use` and path between and within crates resolves, and is `pub` where another crate uses it | None |
| Bare type names are declared or imported | None |
| Calls to functions, associated functions and tuple variants pass as many arguments as they take (about 68,000 resolved, 23,000 of them across crates) | None |
| Struct literals and patterns have the fields, and may name them | None |
| Matches cover the enum's variants | None |
| Trait impls have the trait's items | None |
| Uses of a name whose signature differs between the parents | None |
| Manifests: dependencies, features, targets, `Cargo.lock`; all 686 test files are listed | None |

To see whether it notices anything, 60 names used across crates were taken away one at a time: 55 were noticed, 4 weren't there to take, 1 was missed.

It can't see types: a method called on the wrong type when another type has one by that name, borrows, trait bounds, `Send`, inference, or what macros make. Those are `cargo check`'s to find. On macOS they found one: a local that hid a parameter (section 1).
