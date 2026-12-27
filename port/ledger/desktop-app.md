# desktop-app

`crates/zgx-desktop`: `src/application.rs`, `src/frame_source.rs`, `src/scroll_resample.rs`, `src/wheel_tape.rs`, `src/raster.rs`, `src/lib.rs`, `src/native_host/mod.rs`, `Cargo.toml`. 123 conflicts, all resolved.

Not compiled and no test run: checked by reading, by `rustfmt --check` (parses), and by scripts (conflict markers, doubled items, names and argument counts against the merged tree, each fork commit's lines against the result).

93 fork commits touch these files: **91 kept, 1 found upstream, 1 dropped** (already undone by a later fork commit). Merges added nothing of their own beyond these.

## 1. Kept

`app` is `application.rs`, `fs` is `frame_source.rs`, `sr` is `scroll_resample.rs`, `nh` is `native_host/mod.rs`. A platform in bold is the one the fix is for; none means all.

| Commit | What | Where it lives now |
| --- | --- | --- |
| 7f3caf90b | CSS box shadows in the software raster | **Upstream has it**: `raster.rs`'s own shadow code, tiles included; ours left out |
| 023c4a6b4 | **Windows** child windows as native views | `nh` platform host (`begin`, `apply`, `flush`, `sync_focus`, `pointer_down`), on upstream's `shown_nodes` split |
| 12cf55a1e | Rename to zgx | names throughout |
| b615fe586 | `FrameMode`, `PresentStats` | app `FrameMode`, `PresentStats`, both present paths; `sync_frames` (`continuous`, `unlimited`) |
| 7ea394ea6 | **macOS** background blur radius | app `set_background_blur`, applied again on recreate, fullscreen and unocclude |
| 61ddb7fb7 | **macOS** blur keeps rounded corners | app calls it; the work is in `window_chrome` (desktop-shell) |
| 210b37ae1 | Unsettled layout doesn't close the app | app, layout error branch in `draw_frame`, `keep_unsettled_layouts` in `run` |
| 6d010d5e3 | **macOS** menus change in place | through upstream's `show_menus`, which has our `update_states` |
| b67704f54 | **Windows** child views build and follow zoom | `nh` |
| a609b20d3 | Over the texture budget skips the frame | app frame error branch |
| 8075e943e | **macOS** blur corner held while blurring | app calls it; `window_chrome` |
| 13f0509ad | **macOS** app drags drop on a page | app `over_native`, drag hand-off (upstream's drag generations kept) |
| a0992fe2a | **macOS** drop shield only where the page shows | `nh` export of `shield_drags`; body in `native_host/macos.rs` |
| df223886f | **macOS** window buttons hidden or moved | app `set_window_buttons` |
| 20c9cf8ae | **macOS** window snapshot | app/lib exports; body in `window_snapshot` |
| 8ab2f3e0c | **macOS** handover wait ends early for the send | app `Latch::sent`, `send_from`, `SEND_MAX`, `reset`, inside upstream's latch |
| c86222e28 | Hover sees through pass-through layers | app `sync_cursor`, `hover_cursor_at` |
| 30c11bb63 | Input answered at once, latch waits off | app `INPUT_LATCH`, `input_arrived` |
| 7d4970ff1 | Input frames at most once a refresh | app `input_draw_hold`, `input_draw_at` |
| b17b4a9af | **Windows** click on a maximized title bar | app `windows_title_drag` |
| ff345b1ce | **Windows** nested views show, hide a frame late | `nh` `wants_frame`; app asks for the extra frame |
| d77d8e4e2 | Released app survives stale nodes | app `run` and turn containment |
| 269d3fa0d | Press keeps the hovering cursor | app `sync_cursor`; dispatcher half is core-scene's |
| 4eb52a2d0 | **macOS** backdrop fade | app/nh placement field |
| 9e9578b02 | **Windows** survive a driver timeout, idle when minimized | app error/occlude paths; fs compositor clock `changes`, `next_due`, `DUE_MARGIN` |
| 2e943f664 | **Windows** snapshot | `lib.rs` module |
| 3aa2fc5a5 | **Windows** app turns through move/size (ASK-6, ASK-62) | app user-event turn |
| 5ba792b2d | **Windows** press survives focus moving to a child (ASK-76) | app `deactivate_with` |
| 1b9e3f0f8 | Undrawn turn is its own profiler frame | app `draw_frame` |
| 331407a0b | **macOS** input methods read and edit the field | app `set_text_input_services`, `Ime::Replace` routing |
| 95f25f41d | Stretch state; pictures include the overlay plane | app `over_plane`, `Shown`; region cut by upstream's `pixel_region` |
| fc3d91822 | **Linux** X11 native views | `nh` X11 host |
| 3266b3a48 | **Linux** `prefer_x11` | app `prefer_x11` |
| 0f112d7a4 | **Linux** host answers `wants_frame` | `nh` |
| 855230e8c | **Windows** lost release ends the press | app `CursorMoved` |
| 7a9fbdf3f | Overlay and popup renderers remade | app, `nh` |
| 8523d2cc5 | Lost device makes a new renderer | app `frame_failed`, `recover_renderer` |
| f626485d3 | GPU reports | `lib.rs` `gpu_diagnostics` |
| cd8d3d915 | **macOS** ObjC exception contained | app `catch_turn`; `objc2` feature in Cargo.toml |
| d02557ab0 | `panic_is_contained` | app `Contained` |
| ad20010d2 | Export order | `lib.rs` |
| 2bded6fe3 | Unpaced frames once a refresh | app `update`, `input_draw_hold` |
| c5844730e | `set_opaque` in place | app `set_opaque`, `apply_opacity`, `follow_theme_background` |
| e74d578bb | Formatting | app `apply_opacity` |
| 776b8a464 | macOS cancelled a press with no button down | **Dropped**: 3006034f4 undid it, clicks stopped landing |
| 3006034f4 | **Windows** only for that cancel | app `CursorMoved` cfg |
| 6c2190d1c | Menu localizer | `lib.rs` `set_menu_localizer` |
| fe0f8b91f | Text locale | `lib.rs` `set_text_locale` |
| 144427822 | Right-to-left windows | app, `lib.rs` exports |
| c03c867bd | **Windows** occluded present probed | app present path, `presentation` |
| f3df5c882 | **Windows** swap chain never shown | app `check_shown`, `SHOWN_WITHIN` |
| 797804b14 | **Windows** move/size follows the pointer (ASK-530) | app user-event turn |
| a4a8eb0a5 | **Windows** frame pacing | app `update` |
| cb68b3460 | **Windows** that pacing builds | app `presented_at`, `input_draw_at` |
| 73e28fd8e | **macOS** late scrolls keep their sent times | app `scroll_event_times`; sr `SentTimes` |
| 7cab680fc | **macOS** `frame_due`, `work_due` | app `frame_due`, `Latch::cut_short` |
| ba5e4df95 | **macOS** panels | app `WindowOptions::panel` |
| 43b12feb8 | Empty wakeups aren't profiler frames | app `draw_frame` |
| 263f59b20 | **macOS** scrolls move by refresh | app `refresh_due`; sr `due` with upstream's `sample_for` |
| 86c952295 | **macOS** frame reaches the window server at once | `nh` `commit_now` export, app call |
| e98bd6f92 | `answer_now` | app `answers` |
| 186cfd901 | **macOS** late scroll frame starts at once | fs `missed`; app `sync_frames` |
| 0615b7006 | **macOS** scroll follows the display's refreshes | fs `ExactLink`, `follow_exactly`, `realigned` |
| 3c7bf0985 | **macOS** that link stays on a second | app `EXACT_LINGER`, `exact_until` |
| 6beab3d12 | `drawing()` for a profiler | app `draw`/`draw_inner` |
| 915542dd7 | Stop every window drawing | `main_thread::set_draw_disabled`; superseded in app by 996fd42c9, 1c34d7d12 |
| 317334315 | **macOS** panel hears its Command keys | app `menu_keys`, with upstream's reserved keys |
| 6ce8352ea | Menu action says held (ASK-680) | app `on_menu_action_held`; `held` through upstream's menu queues |
| e7c76cf7c | **macOS** native momentum starts | app `momentum_start`; tapes skip it through upstream's `replaying_tape` |
| dbeea12eb | **macOS** only for the matching scroll | app `momentum_start` |
| c3f3e1636 | **macOS** stalled touch drains first | app wheel path; sr `drain_stalled_touch` |
| 4e009aca2 | **macOS** and says its age | same |
| 1cbf2cb5b | **Linux** X11 keyboard focus | app/nh `has_keyboard` |
| 48cdff2ce | **Linux** no swap chain, drawn on the processor | app `make_renderer`, `draw_in_software` |
| 87ba3d015 | **Linux** snapshot | `lib.rs` module |
| a059664df | Failed frame skipped, `on_recovery` | app `frame_failed`, `Recovery` |
| 66b1828d1 | Lost device told to the app | app `recovered` |
| 1f86a5a8c | Skips don't spin; panics told | app `frame_failed`, `contain` |
| 996fd42c9 | No GPU in a process that never draws | app `create_window`, early GPU |
| 3c0340fd4 | `hold_frames` | app `draw` |
| 2db7c9a58 | It doesn't wake for deadlines | app `about_to_wait_turn` (`draws`) |
| 1c34d7d12 | **macOS** a panel still draws there | app `draws` |
| 7f5524bfe | 120 Hz pacing, kept rendering | fs `next_refresh_index`; app `PlanKey`; scroll half replaced, see 2 |
| 5c6219b87 | No idle redraws, overlay submitted early | app `needs_draw`; `nh` `submit_overlay`, `has_pending`; caret area is upstream's |
| b80971e13 | `EarlyGpu` | app `EarlyGpu`, `with_early_gpu` |
| 6b7558d4e | **Windows, macOS** idle GPU and VRAM | app `HIDDEN_TRIM_DELAY`, `popups_dirty`, `last_frame_heavy`; fs interruptible sleep; `nh` `trim_hidden` |
| c75d8efcb | **Windows, Linux** hosts answer `has_pending` | `nh` |
| a369ed628 | **Windows** NVIDIA Game Filter (ASK-879) | app `check_filtered` |
| f82fd35ec | **macOS** covered window doesn't hover | app `CursorMoved` |
| ec348a37b | **Linux** X11 selection read ahead (ASK-828) | `lib.rs` module, Cargo.toml |
| 9d18d91e0 | **Windows** retries after a renderer panic (ASK-821) | app `recover_renderer` |
| 68f0ff0af | **Windows** precision touchpad phases | app `touchpad_input`, `touchpad_active`; Cargo.toml |
| 9b86e9435 | **Windows** back to the GPU | app `return_to_gpu`, extended to raster windows |

## 2. Choices

Something of Ask's is lost or changed:

- **Scroll pacing (macOS).** 7f5524bfe had the display link pace every scroll, since "a ProMotion panel can report 60 Hz while delivering 120 Hz". Now upstream's: a scroll drawn into tiles runs on the aligned timer (with our exact grid and catch-up), one drawn into Metal drawables on the view's own link. Upstream's `panel_max` handles the 60/120 report. To go back: `let animating = full_rate;` in `sync_frames`.
- **Early draw after input.** Upstream's `acted` test in `update` is replaced by our input stamp with the once-a-refresh hold (30c11bb63, 7d4970ff1).
- **Timed interactions** no longer bypass pacing while the display link runs (upstream's rule).
- **Catch-up** (186cfd901) runs only when upstream's `starts_late` doesn't already claim the frame.
- **Render errors** go through upstream's `contain::run_frame` first. Our retry, rebuild and `on_recovery` sit on top; upstream's 1 to 30 s backoff follows once the rebuilds are used up. A raster window's failures use upstream's containment alone, so `on_recovery` doesn't hear of them.
- **Native menu bar** goes through upstream's `show_menus`: a failure keeps the last bar instead of ending the app.
- **Box shadow, `pixel_region`, caret area**: upstream's code, ours removed.

Both kept side by side:

- The view clock (upstream) and the exact link (ours): two `CADisplayLink`s, never both running (`follow_exactly` only without drawables).
- `SentTimes` (73e28fd8e) stays although upstream b659bb2aa dates scrolls too. `ZGX_SCROLL_SENT=0` turns it off.
- Latch waits stay off by default; `ZGX_INPUT_LATCH=1` turns them on. Windows' `latch_wait` hold is kept, but not for `Unlimited`.

New in this port:

- `return_to_gpu` also covers a window with no renderer. Upstream's `RendererChoice::Auto` opens an opaque 1x window on the raster when only a software adapter is listed, as during a driver reset; ours would never have moved it back. It opens a GPU context first and moves the window only if that one is hardware.

Tests: both sides' are kept. `the_wait_ends_early_enough…` passes `false` for `Latch::decide`'s new `live` argument; the scroll tests that sampled at a bare time use the new signature. No tolerance changed.

## 3. Needs from others

Everything named here was found in the merged tree, but several of these files still had conflicts.

**gpu-core** (`zgx-gpu`)

- `lib.rs` has two `software_only()`: ours (`ZGX_GPU_SOFTWARE`, read each time) and upstream's `pub fn software_only() -> bool` (no hardware adapter, read once). `GpuContext::could_use_gpu` must test **only the environment one**. With upstream's cached one, an app started during a driver reset never returns to the GPU. `make_window_renderer` needs upstream's, and it should answer true for `ZGX_GPU_SOFTWARE=1` as well.
- `system::adapters() -> Vec<Adapter>` stays public with `name` and `kind` (`raster_could_use_gpu` reads them on Windows).
- `pub fn draw_in_software() -> bool`; `GpuContext::{new, is_software, could_use_gpu, same_as, text_system, set_text_language}`; `GpuError::is_unpresentable`; `GpuRenderer::{has_retained_swap_chain, presents_never_shown, presents_filtered, presentation_occluded, trim_hidden, submit_layer_frame, stop_own_swap_chains}`; `diagnostics::{set_held, unoccluded, failed}`. Upstream's `forget_presented`, `drawables_showing`, `wants_drawables`, `take_rephase`, `planes_owed`, `pixel_region`.

**core-scene** (`zgx`)

- `input.rs`: `InputDispatcher::cursor_role_node(&Scene) -> Option<NodeId>`, `hover_cursor_at(&Scene, f32, f32)`, `cursor_at(&Scene, f32, f32)` with 269d3fa0d's press behaviour on upstream's `with_hits`; `input::answers()`; `Trackpad::with_buffered_motion`.
- `widgets.rs`: `Ui::last_input_stamp() -> Option<(Instant, bool)>`, `has_pending_frame_work()`, `refresh_text_geometry()`, `widgets::keep_unsettled_layouts`; upstream's `acted_at`, `spare_work_wanted`, `frames_held`, `native_caret`, `has_scroll_animation`.
- `switches.rs` (conflict near lines 120 to 137): keep `COMMIT_NOW`, `SCROLL_TIMER`, `SCROLL_DUE`, `SCROLL_FIRST`, `CATCH_UP`, `EXACT_GRID`, all in `ALL`.
- `scene.rs` `plane_revisions`; `profile::has_frame_work()`.

**desktop-shell**

- `window_chrome::{set_background_blur, set_opaque, set_window_buttons, in_front, in_size_move, input_waiting, any_button_down, place_buttons}` and the four-argument `apply`; `popup_window::covered`; `native_drag::handed_off`; `native_ime::trace`; `app_menu::{current_key_held, keymap(menus, reserved), show_menus}`; `focus_memory::deactivate_keeping_pointer`; `presentation_retry::{probe_due, probe_again}`; `touchpad::{Touch, Touchpad}`; `main_thread::{frame_due, work_due, set_draw_disabled, hold_frames, frames_held, scrolling, set_scrolling, rest, drawing}`.

## 4. To test

macOS:

1. Scroll feel at 120 Hz: a long page list, a flick, a second flick within a second, and a scroll while something animates. The biggest change here.
2. Typing and clicking while something animates: the answer shows at once. Hold a key down.
3. Idle: a still window draws nothing. Leave Ask covered or minimized, then bring it back.
4. Frame setting on "every refresh" and "unlimited": the counter matches the display.
5. Focus between the address bar and a page, both ways; Command keys in Ask Anywhere's panel.
6. Menu shortcuts, one held down; menu titles after a language change.
7. Swipe between spaces or pages while the app is busy: one swipe, one turn.
8. Sleep and wake, moving between displays with different scales or rates.
9. Opening a file or link from Finder with Ask closed and with it open.
10. Drag a download out of its popover and drop it on the popover and on a page. The hand cursor stays through a press.
11. Blur behind the window: corners, fullscreen and back. A window going opaque and transparent.
12. Japanese or Korean typing, the emoji picker.

Windows:

1. Reset the driver (Win+Ctrl+Shift+B) with a page open, and open a new window during it: both come back to the GPU within a minute.
2. Drag and resize a window while a page animates. Click a maximized title bar.
3. Tab drag out of the sidebar with a page focused.
4. Touchpad scroll, stretch and pinch; a mouse wheel.
5. Minimize, lock, let the display sleep, then return. A game with NVIDIA's filter.

Linux: X11 pages show and take the keyboard; copy in a page, paste in the address bar; a machine with no usable GPU.

## 5. Unsure

- Nothing was compiled. The likeliest breaks are borrow errors in `application.rs` `update`, `draw_frame` and `sync_frames`, and cfg'd Windows and Linux blocks.
- `application.rs` `return_to_gpu`: the raster branch is new and untested. It needs a Windows machine.
- `application.rs` `sync_frames`: `missed` with `starts_late`. Read as exclusive, but only a frame trace will show it.
- `frame_source.rs` `compositor_clock` (Windows) merged without conflicts: both sides' waits look whole, unproven.
- `native_host/dcomp.rs:366` (not mine) still uses `natives.nodes()` where the other hosts use upstream's `shown_nodes(scene)`.
- Drags: our `begun` comes before `begin` with upstream's drag generations. A drag refused at once may leave it set.
- `Cargo.toml`: upstream's `webkitgtk` feature together with our X11 native views, both answering `supported`.
