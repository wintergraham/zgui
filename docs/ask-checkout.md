# The zgx checkout used by Ask

Ask's Luau shell runs on this fork, [wintergraham/zgui](https://github.com/wintergraham/zgui) (the repository keeps its old name): [zeronsh/zgx](https://github.com/zeronsh/zgx) `v0.4.1` with Ask's changes on top, recorded as one merge of the fork's last 0.1.3 commit (`18e4242ba`) and the `v0.4.1` tag. Ask's submodule commit says which version it uses, not a branch here.

This page is for whoever brings in the next release: how to, what the fork changes and why, which tests hold it, and where the two sides were joined by hand.

## Updating

1. Merge the release tag into the commit Ask pins. For any line, `git log -L` on each parent says why it is there. The 0.4.1 port's notes, commit by commit, are on the branch `port/integration` in `port/ledger/`.
2. Where both sides changed the same thing, take upstream's if it covers our case (our tests say so), and carry ours into upstream's structure if it doesn't. Where only one can stay, ours wins only if a commit names a bug a person hit. Check "Upstream's now" below first, so nothing dropped comes back.
3. Text that merges without a conflict can still be wrong. Most faults of the 0.4.1 port were of that kind: "Joined by hand" lists them.
4. Make Ask compile. "Names Ask calls" is what breaks first.
5. Write the generated files again: `ZGX_BLESS=1 cargo test -p zgx-script --test tooling types::` for `types/zgx.d.luau` (edit `zgx.d.luau.in`, never the output), and `ZGX_BLESS=1 cargo test -p zgx-c --test odin_generated` for `bindings/odin/zgx/generated.odin` and the `generated_*.odin` beside it. A new script property or function that Odin doesn't have goes in `bindings/odin/parity/ask.txt`.
6. Run the tests ("Running the tests"), type-check Windows and Linux, then measure Ask against its current build ("Speed").

Never weaken or delete a test to get a pass. When upstream changed on purpose what a test of ours expects, change the test and say why in the commit.

## Names Ask calls

Upstream has none of these under these paths. If one is lost, Ask doesn't compile. Some names look the same upstream and aren't: its `hold_frames` (zgx `frame_hold.rs`) holds one window, ours holds the process; its `FileEvents` is private; its `set_opaque` and `PresentStats` are zgx-gpu's own; its `on_files_drop`, `set_layer_shader` and `aria_hidden` are Rust's, or take less than ours.

| Crate | Names |
| --- | --- |
| `zgx` | `input::answer_now`, `process`, `i18n::set_localizer` |
| `zgx_desktop` | `set_menu_localizer`, `set_family_fallbacks`, `set_text_locale`, `set_layout_direction`, `FrameMode`, `PresentStats`, `on_recovery`, `Recovery`, `work_due`, `frame_due`, `scrolling`, `drawing`, `panic_is_contained`, `gpu_diagnostics`, `set_draw_disabled`, `hold_frames`, `prepare_early_gpu`, `EarlyGpu`, `with_early_gpu`, `on_menu_action_held`, `set_background_blur`, `set_window_buttons`, `set_opaque`, `WindowOptions::panel`, `prefer_x11` |
| `zgx_gpu` | `system::{in_use, draws_in_software}`, `inject::{lose_device, fail_frames}`, `hold_compiles_ahead`, `frames_seen`, `first_frame_unseen`, `check_shaders_in_background`, `GpuContext::prepare_early` |
| `zgx_script` | `precompile`, `FileEvents`, and `ScriptHost`'s `native`, `remove_native`, `on_image`, `shared_signals`, `shared_values`, `action_names`, `function_names`, `run_action`, `run_function`, `view_mounting`, `view_unmounted`, `set_timers_paused`, `set_limits`, `bytecode_cache` |

In Luau: `ui.native`, `ui.trackpad`, `ui.window_snapshot`; `inert`, `keep_focus`, `secondary_passes`, `backdrop_fade`, `drag_when`, `on_files_hover`, `on_files_drop`, `on_bounds`, `on_composing`, `on_history`, `stretch`, `caret_glide`, `bg_shader_image`, a span's `active`; `el:composing()`, `el:push_history()`, `el:set_layer_shader()`; `cancelled` and `age_ms` on events, `keys.at` on a span's click; `aria_hidden` as a state or function; `skip` in `ui.theme.strict`. A property that goes missing is no compile error: Ask's Luau is checked against `types/zgx.d.luau`, so read the errors there.

## What the fork changes

"None" under tests means nothing in zgx would notice it going: look at it in Ask.

### Input and focus

| What and why | Where | Tests |
| --- | --- | --- |
| `inert` (HTML's): a subtree absent for input, the pointer passing to what is below | zgx `input.rs` `set_inert` | only in passing, `paint_over_a_native_view_too_faint_to_see_stays_on_the_base_plane` |
| `keep_focus` is a name for upstream's `focus_on_press(false)`; `secondary_passes` lets a right-click through | `input.rs`, zgx-script `node.rs` | `a_press_inside_what_keeps_focus_leaves_it_where_it_is`; the second none |
| An event whose target was removed after it was chosen is dropped, and a removed node lets go of press, hover and capture. The app used to panic with "stale scene node" | `input.rs` `stale_target`, `forget_removed` | `a_node_removed_between_press_and_move_or_release_frees_the_pointer`, `a_hovered_node_removed_before_the_next_move_is_left_without_routing_to_it`, `a_node_its_own_enter_handler_removes_hears_nothing_more_of_the_move` |
| A button that shrinks under its press takes the click at its edge | `input.rs` `press_targets`, `scene.rs` `hit_test_held` | `a_button_that_shrinks_under_its_press_is_clicked_where_it_was_pressed`, `a_button_whose_container_shrinks_under_the_press_is_clicked`, `what_covers_a_pressed_button_takes_its_release`, `a_button_that_squishes_is_clicked_at_its_edge` |
| A press keeps the cursor hovering showed, whoever captures it; a press through a child keeps the pointer | `input.rs` `cursor_at`, `capture_pointer_on_move` | zgx `tests/cursors.rs`, `a_press_through_a_child_with_its_own_handlers_still_keeps_the_pointer` |
| A focus or selection a script sets in a handler survives the event's default action; work deferred outside an event waits for its batch | zgx `reactive.rs` `defer`, `hold`; zgx-script `element.rs` `again` | `deferred_work_waits_for_the_hold_and_runs_in_order` |
| A disabled node keeps its ancestors hovered | `input.rs` `hover_target` | `a_disabled_child_keeps_its_parent_hovered` |
| Scrolling: a wheel moved onto another view scrolls it at once, a click ends a flick's latch, rows passing under a resting pointer aren't hovered, scripts read the trackpad's phase and a view's stretch | `input.rs` `Trackpad`, `freeze_hover`; `elastic.rs` `report_stretch` | zgx `tests/scroll_latching.rs`, `tests/elastic_scrolling.rs`; the hover part none |
| Drags wait for a gate before they lift, and outlive the keyboard moving into a page (ASK-961) | `compose_drag.rs` `on_drag_gated`; `input.rs` `blur_keeping_pointer` | `a_gated_drag_waits_for_its_gate_and_its_moves_reach_the_source`, `a_drag_outlives_the_keyboard_moving_within_its_window` |
| Selectable text: a press on a control in it ends with its release, and text folding, sliding or arriving under a press selects nothing (ASK-714) | zgx `selection.rs` | zgx `tests/selectable_text.rs` |
| Frames that answer input draw at once, once a refresh at most; an app can ask for one after input zgx didn't hear | `widgets.rs` `input_stamp`; `input.rs` `answer_now` | `input_stamp_marks_acting_input_and_its_pace`, `armed_input_draws_at_once_only_once_a_refresh` |

### Text, fields and lists

| What and why | Where | Tests |
| --- | --- | --- |
| A field keeps what an input method composed when focus or the caret leaves; upstream cancels it. Scripts hear composition start and stop | `text_edit.rs` `finish_preedit`, `widgets.rs` `EditorHandle::finish_composition` | `focus_leaving_keeps_the_composition`, `finishing_a_composition_keeps_it`, `pointer_selection_is_read_only_safe_commits_composition_and_preserves_history` |
| An app's own steps (a removed attachment) sit in a field's undo history | `text_edit.rs` `push_app_step` | zgx `tests/editor_app_history.rs`, `script_steps_undo_and_redo_with_the_typing_around_them` |
| A line over 4 KB is laid out in pieces: a document pasted as one paragraph froze its field. Not where lines have room or marks | `editor_lines.rs` | its four tests there, `a_document_of_one_paragraph_shows_a_part_of_it_and_is_one_line` |
| A caret can glide; on Windows the dots in a name end its words | `caret_glide.rs`; `text_edit.rs` `DOTS_END_WORDS` | the caret none; `dots_between_letters_end_words_where_asked` |
| Links light with a rounded fill, not a focus ring, and say where their words are | `compose_rich.rs` `link_fill` | zgx `tests/links.rs` |
| Lists anchored at their end and followed scroll views follow again only when moved, keep built rows a while, and keep rows while hidden | `compose_variable.rs`, `compose.rs` | zgx `tests/composition_measured_list.rs`, `tests/composition_scroll.rs` |
| Changes within 1/64 of a point count as settled after 8 passes. Far down a long chat, neighbouring floats are further apart than upstream's `SIZE_NOISE` | `widgets.rs` `SETTLED` | `allocation_flipping_between_neighbouring_floats_settles` |
| A released app keeps its last layout and goes on when one doesn't settle | `widgets.rs` `keep_unsettled_layouts` | none |
| Long names are worked out once a frame, and only while assistive technology reads | `semantics.rs` `defer_name` | `a_button_around_a_long_list_is_named_once_a_frame_and_only_while_read` |
| Right to left mirrors physical edges too | `scene.rs` `set_mirror_physical` | none |
| Text in Ask's language: Han faces by the app's locale, missing letters from the face's own fallbacks (Vietnamese in Geist), one CJK face a line at the text's weight | zgx-text `font_cache.rs`; `vendor/cosmic-text` `font/fallback`, `shape.rs` | `a_line_of_cjk_text_takes_one_face`, `an_app_language_decides_which_font_its_han_characters_take` |
| Emoji: a glyph's cell shared across offsets (not on macOS) and given back once; carets measured at the device's scale | zgx-gpu `lib.rs` `free_glyphs` | zgx-gpu `src/emoji_tests.rs`, `tests/emoji.rs`, `tests/emoji_device_size.rs`, `tests/canvas_text.rs` |
| A truncated text's lines and carets stay in its text, and a line a float step too wide shows whole | zgx-text `text.rs` | `an_ellipsis_past_the_texts_end_leaves_its_lines_and_carets_in_the_text`, `ellipsis_leaves_a_line_a_float_step_wider_than_its_box`, `an_ellipsized_layouts_slicing_clamps_past_the_text_end` |

### Scene and layout

| What and why | Where | Tests |
| --- | --- | --- |
| Layout stops at more boxes than upstream's `is_layout_boundary`: percent sizes, clipped flex panes | `scene.rs` `is_allotted_boundary` | `retained_frame_clipped_flex_and_resource_changes` |
| What isn't displayed is measured as hidden and waits for its reveal | `scene.rs` `measure_uncached` | `retained_frame_hidden_mutations_wait_for_reveal`, `a_change_under_a_box_not_displayed_is_given_no_box`, `incremental_layout_matches_a_fresh_one_with_parts_hidden_and_shown`, `a_hidden_rails_rows_change_without_a_box_or_a_frame` |
| A box holding an unsized scroll can shrink in a line taffy lays out | `scene_layout.rs` `compute_retained` | `a_box_holding_an_unsized_scroll_shrinks_in_a_line_taffy_lays_out` |
| A moved or resized box, or a moved layer, damages its own paint alone | `scene.rs` `shift`, `keeps_children`, `damage_layer` | `a_moved_and_faded_leaf_damages_both_places_once`, `a_box_resized_in_place_damages_its_own_paint_not_unchanged_children`, zgx `tests/moving_layers.rs` |
| Fades inside fades: the inner one its own mask, those further out joined | `scene.rs` `fade_mask`, `outer_fade_mask` | `a_fade_inside_a_fade_keeps_the_outer_ones_edges`, `a_fade_two_fades_out_still_reaches_what_is_inside` |
| A sized `ui.presence` is an overlay, not upstream's one-cell grid: `items` is across and `justify` down | zgx-script `lower.rs` `cell` | `a_presence_box_lays_out_as_an_overlay`, `a_presence_box_follows_its_room_as_an_overlay_does` |
| Backdrop blur that ramps from chosen sides (`backdrop_fade`), with tight damage, over native views too | `scene.rs` `BlurFade`; zgx-gpu `blur.wgsl` and the blur planner in `lib.rs` | `progressive_blur.rs` in the tests of zgx, zgx-gpu and zgx-script |

### Native views and windows

| What and why | Where | Tests |
| --- | --- | --- |
| `ui.native`: views the host provides (Ask's CEF pages) in Luau layouts, with focus and pointer mirrored | zgx `native_view.rs`, `web_view.rs`; zgx-script `lib.rs` | `native_views_come_from_the_host_by_key_and_survive_reloads`, `a_web_page_under_a_hidden_kept_page_takes_the_pointer_again`, zgx `tests/native_views.rs` |
| A hidden native view stays in its window. Upstream takes it out, and Ask waits for it to join before it starts the browser | `native_view.rs` `PlaneSplit::mounts` | `a_view_that_does_not_paint_keeps_its_mount`, zgx-desktop `tests/native_mounts.rs` (macOS) |
| Paint too faint to see stays on the base plane, and paint the pointer passes through isn't cut out of a page | `native_view.rs` `NativePlacement::seen`, `passes_pointer` | `paint_over_a_native_view_too_faint_to_see_stays_on_the_base_plane`, `paint_the_pointer_passes_through_is_not_cut_out_of_a_page` |
| A drag drops on a page only where the page shows | zgx-desktop `native_drag.rs`, `native_host/macos.rs` `DragShield` | zgx `tests/native_pointer.rs` |
| Hosts for **Windows** child windows and **Linux** X11 windows | `native_host/child.rs`, `native_host/x11.rs` | none |
| **macOS** windows: blur radius with rounded corners, moved or hidden buttons, opacity changed in place, a panel that takes keys without activating the app, no hover under another app's window | `window_chrome.rs`, `popup_window.rs` `covered`; winit's patches 25 to 27 | none |
| **macOS** files another app only promises (a photo out of Photos) can be dropped | winit's patch 24 | none |
| A picture of a window with its pages in it | `window_snapshot.rs`, `window_snapshot_windows.rs`, `window_snapshot_linux.rs` | none |
| Menus in the app's language, and an action told that its shortcut is held (ASK-680) | `app_menu.rs`; `i18n/localizer.rs` | none |
| **macOS** input methods hear each key in step, on upstream's `SelectionServices`; accessibility queries off the main thread or re-entrant don't abort | winit's patches 17 to 23, accesskit_macos's 16 | `input_methods_read_the_text_with_the_composition_in_place` |

### Frames and pacing

| What and why | Where | Tests |
| --- | --- | --- |
| **macOS** frames are handed over once scheduled, with no wait for the GPU, and reach the window server at once | zgx-gpu `lib.rs` `sync_tile`; `native_host/macos.rs` `commit_now` | `every_frame_of_a_loop_is_drawn` |
| Each write of an upload buffer has its own flag, and a full ring waits for its oldest frame alone | zgx-gpu `upload.rs` `Slot`, `make_room` | the three in `upload.rs`, `every_frame_of_a_loop_is_drawn` |
| **macOS** scrolls move by the display's refreshes, late ones keep the times they were sent | zgx-desktop `frame_source.rs` `ExactLink`, `scroll_resample.rs` `SentTimes` | the tests in both files |
| Frames every refresh or unlimited, and counted; frames held; no GPU in a process that never draws | zgx-desktop `application.rs` `FrameMode`, `PresentStats`; `main_thread.rs` | none of ours |
| Loops nothing shows ask for no frame, where upstream looks four times a second. They wait for `scene::changes` | zgx-script `anim.rs`, `anime/engine.rs` | `a_loop_on_a_hidden_element_waits_until_it_shows`, `a_paint_only_loop_on_a_box_nothing_shows_waits` |
| A frame refused for keeping isn't drawn whole again while what refuses it is there | zgx-gpu `lib.rs` `would_patch`, `KeepBlock`, `refuses_keeping` | zgx-gpu `tests/keep_refused.rs` |
| A clear box over a scroll view doesn't make its copy repaint the view; what a still rounded clip cuts is repainted (ASK-184) | zgx-gpu `lib.rs` `shows`, `past_round` | `a_clear_box_with_a_decoration_over_a_scroll_view_repaints_nothing`, `a_scroll_under_a_clear_box_draws_only_what_came_into_view`, `a_scroll_view_past_its_cards_rounded_clip_repaints_what_the_clip_cuts` |
| Texts of the last three scales are kept, so zooming back shapes nothing | zgx-text `prepared.rs` `TextCache::rescale` | `a_scale_come_back_to_shapes_nothing`, `texts_put_aside_go_with_the_rest` |
| Layers over the budget together stay as sharp as the display (ASK-400); one too large to draw at all is left out | zgx-gpu `lib.rs`, the layers' sizing | the layer tests in zgx-gpu `tests/pixels.rs` |

### Shaders, GPUs and recovery

| What and why | Where | Tests |
| --- | --- | --- |
| Shaders and scripts compile ahead, held while Chromium starts; Metal libraries ship with the app | zgx-gpu `warm.rs` `hold`; zgx-script `ahead.rs`; wgpu-hal `metal/device.rs` `shipped` | `a_hold_keeps_compiles_waiting_and_nothing_waits_on_itself` |
| A lost device makes a new renderer, a frame that fails is skipped, and the app is told | zgx-desktop `application.rs` `frame_failed`, `Recovery` | zgx-gpu `tests/device_loss.rs` (upstream's too), `a_turns_panic_is_caught`, `an_objective_c_exception_under_a_turn_is_caught_as_a_panic` |
| Shader fills that sample an image | zgx `decoration.rs` `Background::ShadedImage` | `shader_fills_sample_their_image` |
| A log line stderr refuses is dropped, not a panic (ASK-977) | the `eprintln!` of zgx, zgx-text, zgx-gpu, zgx-desktop, zgx-script and zgx-run | none |

**Windows** alone, none of it run since the port:

| What and why | Where | Tests |
| --- | --- | --- |
| A window leaves its swap chain when a driver's filter draws into its buffers, NVIDIA's (ASK-879) or any other | `dxgi_present.rs` `filtered`, `Watch` | `a_loaded_filter_takes_the_window_off_its_own_swap_chain`, `a_filter_is_noticed_by_what_it_draws` |
| A swap chain that is occluded, never shown or refuses its size is asked again or replaced | `dxgi_present.rs`; `presentation_retry.rs` | `an_occluded_present_is_asked_about_less_often_until_it_shows`, `platform_occlusion_waits_for_the_platform` |
| Draws on the GPU the displays hang off, and goes back to it after a driver reset | zgx-gpu `system.rs`; `application.rs` `return_to_gpu` | `the_device_is_on_dxgis_first_gpu_for_low_power_that_drives_a_display` |
| Fonts without hinting of their own (Geist) are light-hinted, not DirectWrite's (ASK-2) | zgx-text `text.rs` `drawn`; cosmic-text `swash.rs` `light_hinted` | `an_unhinted_fonts_glyphs_are_light_hinted` |
| Precision touchpads scroll in phases | zgx-desktop `touchpad.rs` | its three tests |
| Presses and moves survive the keyboard going to a page (ASK-76, ASK-507), and the app turns while a window is moved (ASK-6, ASK-62, ASK-530) | `focus_memory.rs`, `window_chrome.rs` | `a_press_goes_on_when_only_the_keyboard_leaves`; the rest none |
| Frameless corners reach 16 points; a window reopens at its size on another monitor | `windows_caption.rs` `RESIZE_CORNER`; `window_place/win32.rs` | `a_saved_frame_fits_the_monitor_it_reopens_on`; the corners in `windows_caption.rs`'s tests |

**Linux** alone: a window without a usable swap chain is drawn on the processor (`draw_in_software`), X11 can be preferred to Wayland, the keyboard is the window's own wherever the pointer is (winit's patch 28), and a selection a page owns is read off the UI thread (`x11_selection.rs`, ASK-828). No tests.

### Scripts and measuring

| What and why | Where | Tests |
| --- | --- | --- |
| A required module's top level belongs to its script, whatever required it first. In upstream its timers go with the effect that did | zgx-script `lib.rs` `require_module` | `a_module_first_required_in_an_effect_keeps_its_timers_as_the_effect_reruns`, `a_module_first_required_in_a_component_outlives_it` |
| Memory is collected in steps a beat apart, and garbage growth is capped at 32 MiB | `interrupt.rs` `GC_SPACING`, `MAX_GC_GROWTH` | `the_memory_alarm_collects_in_steps` |
| A script out of time says what the time went on, and a slow host action doesn't count | `lib.rs` `explain_budget` | `running_out_of_time_says_what_the_time_went_on`, `a_slow_host_action_is_off_the_handlers_clock` |
| Bytecode is kept on disk; timers hold while the host is out of sight; a batch's theme writes publish once | `lib.rs`, `timers.rs`, `theme.rs` | `a_host_caches_disk_scripts_bytecode`, `paused_timers_hold_until_resumed`, `theme_writes_in_a_batch_apply_together`, `batched_writes_publish_once_and_reads_see_them` |
| Converted tables and shared records are reused; a computed that returns functions keeps the rest of its value | `value.rs` | `retained_frame_patch_keeps_deep_values_and_updates_rows`, `a_filtered_list_gives_back_its_own_rows`, `a_computed_returning_functions_keeps_the_rest_and_names_itself` |
| Animations: a stalled frame advances by one frame, a target that isn't finite ends, moved rows slide from where they showed | `anime/engine.rs`, `anim.rs`, `motion.rs` | `a_spring_or_tween_to_a_target_not_finite_ends`, zgx-script `tests/layout_motion.rs`; the stall none |
| Patterns leave multibyte characters whole on macOS | `ctype.rs` | `patterns_leave_multibyte_characters_whole_under_a_utf8_locale` |
| The CPU and memory of a family of processes, for Ask's monitor | zgx `process.rs` | its tests there |
| Ask's runner and labs | zgx-script `examples/ask_ui.rs`, `controls_lab`, `navbar_lab`, `quick_ask`, `sidebar_pip`; `tests/ask_ui_snapshots.rs` | a test file each |

Vendored crates we change further are `winit`, `accesskit_macos`, `cosmic-text` and `wgpu-hal`. Each has a `ZGX_PATCH.md`.

## Joined by hand

Where a merge can look right and be wrong. Look here first when something breaks.

| Place | What to know |
| --- | --- |
| `scene.rs` `is_allotted_boundary` | Ours beside upstream's rules. If a test that counts layout nodes fails, start here |
| `scene.rs` `shift`, `damage_layer` | Both sides keep a moved node's ink. Smears around moving layers point here |
| `scene.rs` and `scene_layout.rs`, what is hidden | Upstream's layout stops don't know our mark for hidden parts. Without `measure_uncached`'s answer a box gets infinite width, and Ask asks for 120 frames a second at rest |
| zgx-gpu `sync_tile` and `upload.rs` | Upstream waits for presented frames and ours don't. Its list of buffers to free needs a flag for each write, or one layer draws with another's quads |
| `native_view.rs` `mounts` | Upstream's hosts mount what paints. Ours mount what is registered |
| `dxgi_present.rs` `Chain` | `device` stays the last field, or Direct3D unloads while its objects are still to be released |
| zgx-gpu `free_glyphs` | Upstream gives cells back one at a time, ours share them: hold them by place, or `shelves.rs` panics |
| zgx-gpu `software_asked` and `software_only` | The environment's answer and the machine's. `could_use_gpu` asks the first, or an app started during a driver reset never goes back to the GPU |
| zgx-script `lower.rs` | `with_drag` before `with_events`, the reverse of upstream, so a row that is pressed and dragged does both |
| zgx-desktop `text_store.rs` | It lets go of a composition the editor ended; both commit on blur, and the text came twice |
| zgx-desktop `application.rs` | Two `CADisplayLink`s, upstream's view clock and our exact link, never both running |
| zgx-script `anime/engine.rs` | Upstream's baked loops are left out of our sleeping |
| zgx-script `lib.rs` | `real_paths` and `read_stamps` are two caches. A saved file that doesn't reload points here |

## Upstream's now

Ours were dropped for these. Don't bring them back:

- CSS box shadows, truncation past the longest word, dashed underlines (`LineStyle::Dashed`), `underline_color`, `on_aux_click`.
- Menus changed in place, a hidden presence that lets the pointer through, a trackpad's fresh latch (`scroll_gesture`), the distance before a drag selects.
- Images cached at drawn size, flat fills under rounded clips, the scroll copy planner, DirectWrite's text and Core Text's glyphs and emoji.
- The incremental accessibility walk, and `SelectionServices` for input methods in place of our `TextInputServices`.
- `LiveBox` for easings in a layout box, the shader compile order, edge hit tests on Windows (ours adds the corner).

Upstream's rules that Ask's scripts follow since 0.4.1: a timer made in an effect ends as the effect runs again, a script has no time or memory limit unless the host sets one, and there is no plugin API. An unsized scroll is as large as what it holds. Overlapping parts of a fading box fade as one group.

Dropped for speed alone: blurs that read their target directly, clip tables packed in the vertex ring, text keys for each chunk.

From upstream after `v0.4.1` this has `6ee126d2b`, `626267dc5`, `9fd325fcf` and `b3c86322b`: a glyph batch holds its fonts, a block's break stays in its text runs, and a panic answering AppKit doesn't abort. The next tag brings them again.

## Running the tests

Inside an Ask checkout, run them with `LUAU_CXXFLAGS` empty. Ask's `.cargo/config.toml` turns Luau's asserts off, and `luau_asserts_follow_debug_assertions` fails with that.

```sh
export LUAU_CXXFLAGS=
cargo test --locked -p zgx -p zgx-text -p zgx-gpu -p zgx-desktop -p zgx-run
cargo test --locked -p zgx-script --all-features
cargo test --locked -p zgx-c
```

- A test file must be listed in its folder's `main.rs`, or it never runs. Three of ours weren't.
- zgx-gpu needs a GPU, and its default features: without them 13 tests fail, as in `v0.4.1`.
- A `TestApp`'s time moves with its frames. Use `skip_frames`, not a sleep.
- Windows' own: zgx-gpu `tests/{present_altered,present_filter,direct_write_glyphs,adapter}.rs`, on a desktop with a GPU.

## Speed

Compare Ask with its current build, on the same Mac, at least three rounds. `zgx inspect switch NAME off` turns one mechanism off in a build with the `trace` feature (`zgx/src/switches.rs` lists them), and a traced frame's notes say why it was drawn whole, waited or repainted a view. The benches: `upload_wait_bench`, `blur_bench` and `swipe_bench` in zgx-gpu, `zoom_bench` and `paste_bench` in zgx-desktop, `chrome_bench` and `navbar_bench` in zgx-script.

Slower than on 0.1.3 and accepted, both well inside a 120 Hz frame:

- Hiding the sidebar, CPU p95: about 3.7 ms against 2.4. Part is the layer its fade draws in; for the rest no cause was found in the code.
- The swipe between spaces, CPU p95: about 2.6 ms against 2.1. A group's layer is drawn again while layout runs under it, though only its opacity changes.
- The first visit to a zoom level: every text is shaped for the new device scale.

## Open

- Windows and Linux have only been type-checked at this version. First on Windows: driver filters, closing the last window on a real GPU, Geist at 100 to 150%.
- `translated_hlsl_matches` fails until `blur.hlsl` and `dxbc/blur_*.dxbc` are made again on Windows with FXC. That is the `d3d11` feature, which Ask doesn't use.
- The names in `bindings/odin/parity/ask.txt` aren't bound in Odin.
- `ShownFrame::read` waits for the window's frame, but not for a loop's sheet just drawn.
- Clippy hasn't run on the joined tree, and `cargo fmt --all --check` lists 172 places in it.

## Fetching it

For Ask itself:

```sh
git submodule update --init --recursive zgx
```

Alone, on Linux or macOS:

```sh
git clone https://github.com/wintergraham/zgui.git zgx
cd zgx
git checkout <the commit Ask's submodule names>
```

The [README](../README.md) has the Linux libraries and build commands. Desktop examples need a graphical session, and GPU tests a supported adapter.

## Older branches

The engine Ask used before, newest first: `ask/v0.1.3` (from 2026-10-27), `ask/menu-bar`, `ask/zgx`, `ask/zeronsh` (before the zgx rename), `ask/browser-mvp` (until 2026-10-24).

Work copied from the t3 worktrees, uncommitted changes included: `codex/ask-t3-exact`, `ask/browser-mvp-up`, `codex/t3-project` (demo windows, profiler), `t3/import-navbar-lab`, `t3/import-controls-motion-lab`, `worktree-ask-onboarding`, `feat/frame-profiler`, `fix/native-layers-input-pacing`, `codex/upstream-main` (upstream on 2026-10-23).

The fork's `main` is an old line that Ask doesn't use.
