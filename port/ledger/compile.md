# compile

The joined tree: making it compile, then making zgx's own tests pass.

**State: the workspace compiles on macOS with all its targets, and zgx's own tests pass there** (aarch64, Rust 1.99.0, a VM with a GPU and a 1x screen). Windows and Linux type-check, with their C and C++ stood in for; nothing has run on either. Counts and what couldn't run: section 6. All eight areas are in (gpu-rest merged at 839593f05).

That holds with 53700b4ec (section 2c), the native view fix (2d) and 18e4242ba (2g) merged. 2c's Direct3D 12 work is checked by reading and by its types only.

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
| zgx-desktop `application.rs`, `replaying_tape` (**Windows, Linux**) | Upstream's field is macOS' only; our use of it isn't (ours was `Tape::happened`, everywhere): E0609 off macOS | The field is everywhere, and a replayed event has the tape's time there too, as in ours |
| zgx-gpu `lib.rs`, `hold_compiles_ahead` (**Windows, Linux**) | The gate is on every platform since gpu-rest, its way in still macOS' only, so it was dead code elsewhere | Exported everywhere |
| zgx-gpu examples `swipe_bench`, `blur_bench` (**Windows, Linux**) | `take_gpu_time` is macOS' only: E0599. `swipe_bench` is ours and never compiled elsewhere | No GPU time there, as upstream's benches |
| `bindings/odin` | Ours adds 125 names Odin's bindings don't have, and moves the numbers of others, so zgx-c's parity tests failed | The generated numbers are written again (`generated.odin`); the 125 are listed as exceptions in `parity/ask.txt`. **They aren't bound in Odin** |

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

## 2c. Ask's newer pin, 53700b4ec

Four commits after 04ffeee24. Compiles on macOS, and type-checks for Windows (with and without `d3d11`) and Linux; its Windows parts have run nowhere. Conflicts in `zgx-gpu/{Cargo.toml,src/lib.rs,src/dxgi_present.rs}`, `zgx/src/input.rs` and `docs/windows.md`.

| Commit | Where it is |
| --- | --- |
| 1210b963c: a log line stderr refuses is dropped, not a panic (ASK-977) | The `eprintln!` of zgx, zgx-gpu, zgx-desktop and zgx-script, as it was. **Also in zgx-text and zgx-run**: upstream split zgx-text from zgx-gpu, so its lines had lost the guard, and Ask uses zgx-run itself. zgx-video, zgx-c, zgx-module and the `zgx-run` binary still print with std's: Ask uses none of them, and ours guarded none |
| 2421f988d: a drag goes on when the keyboard moves into a native view (ASK-961) | `dispatch_impl` takes `keeps_drag`, as ours. In the port `blur_keeping_pointer` went through `dispatch`, for what the pointer lock does on a blur, so `dispatch_entry` carries the flag and both hold |
| 6e19ed7aa: a renderer's swap chain lets go of Direct3D before it's unloaded | **The cause was in upstream's code too.** `Chain` had `device: wgpu::Device` first, so the last renderer to go could unload `d3d12.dll` while the chain's own queue, device and buffers were still to be released. Upstream shares the device between renderers, but holds it weakly; only WARP's is held for the process, which hides this on a machine without a GPU. `device` is the last field again |
| 53700b4ec: a window leaves its swap chain once a driver's filter draws into its buffers | **The cause was in upstream's code too**: its chain also keeps the frame in two flip-sequential buffers, and `filtered` knew only `NvCamera64.dll`. The fix reaches the new path, below |

How the filter's check meets upstream's presenting, by reading:

- Every Direct3D 12 present of a chain of our own goes through Windows' `present_layer`. `Watch::given` copies its strips there, in the frame's last encoder, after everything drawn and before the buffer turns to `PRESENT`.
- `Watch::back` runs in `begin_layer_frame`, as a buffer is chosen and before anything draws into it. The catch-up and scroll copies only read the shown buffer.
- The frame's number given is the one `LayerPresent::presented` records, so a present that failed, or a buffer drawn since, drops the look instead of comparing.
- Upstream also lets the buffers go in `match_background` and `resize_to`; both forget the look, as `begin_layer_frame` does.
- Once noticed, `presents_filtered` says so, zgx-desktop's `check_filtered` makes the renderer again, and the new one takes wgpu's swap chain.
- Surfaces that present through wgpu's swap chain already (planes, `for_window_visual`) copy whole frames, which are filtered once. Not watched, as in ours.
- `view_host.rs` has a device before its raw fence as well, but keeps its `Instance` last, which holds the library. Not changed.

**Not covered: Direct3D 11** (`d3d11` feature, off by default). Its frames are submitted as they're recorded, so `given` never runs and no filter is noticed by its pixels. The unload can't happen there: `d3d11.dll` is linked, not loaded.

## 2d. A native view that doesn't paint stays in its window

`port/compare`, fde5bf52e: one commit on ac36e0044, merged here. Found by the first run of the ported Ask: signed out, it hides its page view and waits for it to join the window before it starts the browser, so nobody could sign in.

**Cause.** Upstream's 4e7db4034 made the hosts mount only the views a frame paints. Its case: one page registered at two live nodes went to whichever clip was placed last, so clicks fell through it.

**Fix.** `PlaneSplit::mounts` lists the nodes to mount: one for each view (`shown_nodes`, which takes the node that shows), painted or not. The macOS and DirectComposition hosts mount those, and hide the ones that don't paint. Upstream's case is as it was. A change in the mounted nodes is presented with the frame, a first one with only a hidden view too, and the host stays active until the last hidden view is out. A node that doesn't paint leaves a view alone that another window holds.

| | 9b86e943 (by reading) | ac36e0044 | Now |
| --- | --- | --- | --- |
| `hidden` in a script (display none), Rust's `invisible()` | In the window, hidden | Taken out; never joined if it started so | In the window, hidden |
| Opacity 0, its own or an ancestor's | In the window, hidden | The same | In the window, hidden |
| No size; clipped away or off the screen | In the window, hidden | Taken out when the walk leaves it out, which no test pins | In the window, hidden |
| `ui.show` false | Unmounts the node, so the view is taken out | The same | The same |

Popup windows host no native views of their own. Windows' child windows (`child.rs`, what Ask uses) and X11 mount every registered view, as they did: not changed.

Seen while there, **not changed, by reading**: on X11, one window at two nodes stays unmapped when the node registered first shows again (both parents). With one page at two nodes that are both hidden, the one registered last has it, so it may change clips within its window.

## 2e. Emoji: glyph cells and widths

`port/compare`, 5d43e7f4c: five commits on fde5bf52e, merged here. The first two faults were found in the ported Ask's composer; the others by looking for the same mistakes nearby. The panic came of the join: sharing a colour glyph's cell across offsets is ours, giving cells back one at a time is v0.4.1's. The last three are v0.4.1's own.

| Fault | Cause | Fix |
| --- | --- | --- |
| A panic in `shelves.rs` while text with emoji changes | A colour glyph's cell is listed under each subpixel offset it was met at, and was given back once for each | Cells are held, counted and given back by where they lie (`free_glyphs`) |
| An emoji drawn up to three quarters of a pixel off (macOS) | Core Text draws an emoji at its offset, so the shared cell showed the one met first | No sharing on macOS; Windows and Linux share as before |
| A field's caret, clicks and selection too far right after emoji at 1.5x and 2x (macOS) | `editor_font` left `FontStyle::device_scale` at 1x, where an emoji under 25 device pixels is set wider | It takes the field's scale |
| A sharp shadow beside a blurred one shows other glyphs | Its kept quads (`BlurredText::phased`) read cells that had been given back | `free_glyphs` clears them, so they are placed again |
| A canvas's centred or end-anchored label with emoji lies off its anchor at 1.5x and 2x (macOS), and `measure_text` in a drawing is too wide | Measured at 1x, drawn at the scene's scale | `Scene::measure_text_on_device`. A canvas that pans and zooms sets its text once, in points, and measures so still |

Looked at and right: the caches of SVGs, icons, texts and editor layouts, blurred glyphs' cells, and a window moving between scales.

Seen there, **not changed**:
- An anchored canvas label isn't placed again when only the window's scale changes, until the canvas redraws.
- Text drawn into a canvas's raster is spaced as at 1x.
- `device_text.rs` drops the entries of transformed glyphs past 1,024 matrices without giving their cells back, so they stay taken until the atlas starts again.
- `ui.measure_text` in scripts measures at 1x. Ask doesn't call it.

## 2f. A port at rest asked for 120 frames a second

`port/compare`, 2fb80fc30: four commits on 5d43e7f4c, merged here at 6bee7a98f. Found by measuring the ported Ask at rest: until Settings was first opened it asked for every frame and drew none. Two faults, one feeding the other.

| Fault | Cause | Fix |
| --- | --- | --- |
| A box under a node not displayed gets a width of f32::MAX or infinity, and x = inf, when something in it changes | Lost in the join. What is hidden is measured under a mark, a forced width of infinity. Ours refused such a box as a layout boundary; upstream's rules for where a walk may stop (`is_layout_boundary`, `stops_alone`, `set_style_within`) don't ask, and only our `is_allotted_boundary` still did. So a box of a fixed size, as a scroll view's viewport is, was laid out by itself under that mark | Asked for again under that mark, a box is measured as hidden (`measure_uncached`). The stops stay upstream's, but for a box in its parent's flow, which isn't laid out alone while hidden. Refusing every stop, as ours did, left work for the next layout above, which `compose_remove_native` counts |
| A tween or spring to a NaN never ends | It stops where the value equals its target, and a NaN equals nothing. The same in v0.4.1 and in ours, which never made the NaN | A target that isn't a number is passed over and the last one kept, as a sound's binding does (`audio.rs`). One with no end is landed on at once |

The first fault also explains the icons missing from Ask's narrow settings rail at 56c0ed54e. A flush works out the inks of what a translucent node holds, hidden or not, so the rows' cached ink was at x = inf. Shown, `Scene::shift` moved it by minus infinity, to NaN, and kept it as valid: a whole repaint draws such a row, one cut to its damage doesn't. Reproduced in zgx by a copy of the rail (e777bea2a, merged at 3aa8c8a65: the test alone, no code). Both are confirmed fixed in Ask built with 0099ac9f0, by the test agent, with Ask's own guard in `popover.luau` and without it: 5 frame records in 15 seconds at rest where there were 1,800, and the rail's icons and highlight drawn at every step.

## 2g. Ask's newer pin, 18e4242ba

One commit on 53700b4ec: a wrapped line over 4 KB is laid out in pieces, so a document pasted as one paragraph no longer freezes its text area. v0.4.1 lays such a line out whole, as ours did.

`editor_lines.rs` keeps all of v0.4.1's (spans that shape, atoms, pictures, room, marks, scroll groups, `LineCache::shown`) with the pieces on top. Highlighters are given the text's own lines and a piece takes its part of the spans, the atoms' too.

| Different from 18e4242ba | Why |
| --- | --- |
| A text area whose lines have room (`set_line_insets`) or marks (`set_line_marks`) has no pieces: a very long paragraph there is shaped whole, as v0.4.1 does | Both are given by the text's line and drawn once for it (the space above it, a quote's rule, a scroll group). Marks set or taken away lay out anew a text with a line that long |
| The lines above the caret aren't shaped before scrolling to it where lines have room | Each would be asked for its room at every draw: `a_theme_change_remeasures_nothing_..` counts it |
| A caret between two pieces gives an input method one row (`EditorHandle::text_area`, `baseline_at`) | Both pieces hold that byte, so its place spanned two rows |

Known limit: a picture (`SpanStyle::inline_svg`) whose text a cut falls in, one in 4 KB of the same line, would show in both pieces. Cuts come after a space where one is near, so a picture's text without spaces is safe in ordinary prose.

## 2h. Slower than Ask's 0.1.3: tab switching and zoom

In `port/integration` since ece3417ae, compiled and measured on an M5 Pro with macOS 27.3.1. Against our fork at 53700b4ec, Ask on the port took 36 ms against 20 for a cold tab switch, and 7.3 against 3.7 ms p95 for a zoom step. **Ask itself has not been run with the fixes yet.**

| What | Cause | Fix |
| --- | --- | --- |
| Tab switching: encodes of 5 to 25 ms that execute few instructions (200,000 to 325,000), so waits | The upload ring has four buffers. With all in flight, the port waited for every frame committed (`finish_all_direct`). Ours waited for one since 5c6219b87, which the merge lost. The bench shows the wait; that it is what Ask's tab switch waits for is likely, not proven | `MappedRing::make_room` waits for the direct frame committed first of those reading a buffer, and an idle buffer too small is replaced without a wait. The wait is noted in devtools' trace |
| Zoom: coming back to a scale shaped every text again | Upstream lays text out for its device scale (runs a whole number of 64ths of a device pixel, Han faces by device size), and cleared the text cache as the scale changed | `TextCache::rescale` puts the texts aside, for the last three scales (`PARKED`), and takes them back with their scale. A window at rest, or a font changed, drops them |
| Zoom of a scrolled page: each step laid out twice, about 3M instructions a step | `text_rescaled` lays text out again at a new device scale, but as the next frame begins, after `apply_zoom` had already laid it out. It does so only for a page scrolled down (`zoom_anchors`), and the bench's was at its top at first, so the second table shows none of it | `apply_zoom` takes it before its own layout. `zoom_bench` now scrolls its page |

`upload_wait_bench`, 32 layers, 120 bursts, medians, 7.8 ms a frame alone:

| ms | Without | With |
| --- | --- | --- |
| Frame 5 of a burst | 39.97 | 17.67 |
| Frame 6 | 0.03 | 7.38 |
| A burst together | 40.2 | 25.2 |

`zoom_bench 16 30`, page scrolled, medians, million instructions (times were too noisy):

| | 53700b4ec | Without | With |
| --- | --- | --- | --- |
| New scale, all | 52.4 | 86.7 to 87.1 | 84.1 to 84.4 |
| its layout | 30.1 | 47.1 | 44.1 |
| Back to one, all | 22.4 | 57.5 | 28.2 |

The same with the page at its top, ms and million instructions:

| | 53700b4ec | Without | With |
| --- | --- | --- | --- |
| New scale, all | 3.74 / 52.3 | 7.22 / 83.4 | 7.26 / 83.3 |
| its layout | 2.19 / 30.5 | 2.80 / 44.0 | 2.90 / 44.0 |
| its paint | 1.53 / 21.7 | 4.30 / 38.9 | 4.20 / 38.7 |
| Back to one, all | 1.74 / 22.4 | 3.56 / 54.5 | 2.46 / 28.0 |
| its layout | 0.13 / 0.7 | 2.53 / 44.0 | 1.35 / 18.1 |
| its paint | 1.55 / 21.2 | 0.94 / 10.0 | 0.97 / 9.6 |

Left as it is; the coordinator accepts what a first visit to a scale costs:

- **A new scale's layout.** Every text is shaped once for the new device scale; ours only broke its lines again. Upstream's on purpose.
- **A new scale's paint.** Coming back to a scale draws the same frame, its glyphs rasterized into a new atlas, for 9.6M instructions. The other 29M are what only a scale's first frame does: Core Text makes a font for each size and weight at that scale and Core Graphics its glyphs (`core_text_glyphs.rs`; ours drew them with swash), and the texts in view get their lines placed. That is upstream's text, so it stays; the step is under a 120 Hz frame. Measured with `boxes`, which draws no text: a new scale and one come back to cost the same (paint 0.70M and 0.67M, layout 3.61M both), so all of the difference is text's.
- **Coming back, layout 18.1M against 0.7M.** The new scale invalidates every node (`fonts_replaced`), so each text is measured again, from the cache.
- **Frame 5 waits 17.6 ms, not 7.8.** That is one frame: a lone frame after a rest of 100 ms takes 17.8 ms, as the GPU's clock is still low. A window's own frames are held to two in flight by `wait_submission`, so they seldom fill the ring.
- The port's paint takes about 2 ms more a tab switch, with about as many instructions in its largest frame. No cause found, nothing changed.
- Hiding and showing the sidebar probably waited as tab switching did; not looked at apart.

`upload_wait_bench` (zgx-gpu) compares the port with and without the fix: 53700b4ec waits for each offscreen frame. `zoom_bench` (zgx-desktop) builds at 53700b4ec too.

## 2i. One frame of a loop was never drawn

The merge's: neither parent's code does it alone. v0.4.1 has the list of flags below, but waits for each frame it presents, which empties it; ours presents without a wait (5c6219b87) and has `finish_all_direct`, but no list. Together, a loop a layer plays (`loops.rs`) had one blank cell in its sheet, the first in 23 of 30 windows and the second in 7, so it blinked once a round, and a read of the window in that frame missed it. The cause below is from the code, and fits every one of those 30 windows. With the fix, at a9a8eea0c, `loop_read_probe` found no blank cell in 30 windows and no read missed.

A direct frame's upload buffer has a flag that says it may be written again. Three things set it: Metal's completion handler, the ring, and `finish_direct` or `finish_all_direct`, from a list (`metal_inflight_ready`) that also keeps the flags of frames presented without a wait. The flag belonged to the buffer, not to the frame, so:

1. The window's frame is presented, not waited for; its flag stays in the list.
2. Its buffer comes free, and the loop's first cell takes it (its second, if the frame was still running).
3. The fifth cell finds all four buffers in flight. `finish_all_direct` sets the flags in the list, and so frees the buffer of a cell the GPU has not drawn.
4. The fifth cell's quads go over the first's, which then draws them outside its own scissor: nothing.

This is not only loops: any frame that repaints several layers through wgpu after a direct one could draw one of them with another's quads.

The fix: each write of a buffer has a flag of its own (`Slot::written`), so letting go of an earlier use, late or twice, does nothing. It also covers a completion handler that runs after `make_room` or `finish_direct` stopped waiting. `MappedRing::completed` is gone: a direct frame's buffers are never `remap` once it is committed (`take_remap`), so all it could free was a wgpu frame's, encoded and not submitted yet.

A frame repainting more than four layers now waits for a buffer where it wrongly took one before.

## 2j. Upstream after v0.4.1

`zeronsh/zgx` main was at 09144063f, 11 commits past the tag we merged. What was taken passes on macOS (section 6).

| Commit | |
| --- | --- |
| 6ee126d2b, 626267dc5 | Taken. A glyph batch holds its fonts until it is drawn: a freed CTFont crashed macOS apps once 64 sizes were cached. The port has that code |
| 9fd325fcf, b3c86322b | Taken. A block's break stays in its text runs, and a panic answering AppKit doesn't abort: selectable rich text crashed under assistive technology on macOS. Its patch note is number 17 here, as 16 is ours |
| 4f2af5c47, 9ebf74d1d | Left. Old scripts' `private` and `hook = false` load again, and a script's command ids are its own again: for Zeron's plugins, neither macOS nor Windows, and it changes command ids |
| 32edad998 | Left. The 0.4.1 version bump and Linux release build |
| 6fc632c5c, 31f5b97d3, 3e90e9773, 09144063f | Merges of the above |

## 2k. Scroll frames drawn whole to keep a frame that never patches

**Tested at 8b0182801: it fixes Ask's space swipe (2.28 ms), not its chat scroll (section 2l).** zgx-gpu's tests pass with it (930). Ask's test of the port at 000b02ad1 has chat scroll frames that copy their pixels and still paint about as much as a whole frame: 2.7 M instructions against 0.6 M in today's Ask, the GPU 5.3 ms against 0.9. Slow frames, at a flick's start and end, cost 0.6 to 0.8 M.

Read from the code: `would_patch` counted any frame repainting over a tenth of the window as one a kept frame would patch, so that after two in a row the next is drawn whole and kept. But a scroll repaints a subtree, which `render_kept` splices only when half the window is damaged; below that no frame patches. Usually the first try sets `refused`, and it stops. It doesn't where the window can't be kept for something `keep_settled` has no item to block on (a plane, an effect), or whose item changes each frame (a fade): then every such frame is drawn whole. The port's flicks move further a frame than today's, so more frames pass the tenth.

- `would_patch` now counts a frame that repaints more than leaves only from `SPLICE_DAMAGE`, as `render_kept` does. Leaves alone count from `KEPT_SHARE`, as before.
- 53700b4ec and v0.4.1 have the same rule; neither is known to reach it in Ask.

## 2l. Why a frame was drawn whole: notes and two switches

**For finding the chat scroll's cause, which it did (section 2m). No fix. zgx-gpu's tests pass with it (f9becb47b: 930).** At 8b0182801 a flick in Ask's chat still has two cheap frames, then frames that paint and draw about as much as a whole one (2.4 M instructions, the GPU 6.7 ms) until a refresh is skipped. That is the count `would_patch` keeps (`KEEP_AGAIN`), so the frames are likely drawn whole to be kept, and the kept one lost to the next frame. The data doesn't say so, nor what loses it.

- While devtools trace, a frame notes: what share of the window it drew; that it was drawn whole to be kept, and why; that it was then not kept, and why; that it lost the kept frame, and why; or that it drew the kept frame, and how much of it was made again. Nothing is worked out for a note without tracing.
- `zgx inspect switch kept_frames off`: no frame is kept. `kept_glass off`: none is while what repaints reaches a visible backdrop filter, and the one kept before goes. The second is 53700b4ec's rule (`blur_touched`), which v0.4.1 doesn't have. Built without `trace`, both are always on, so nothing changes.
- Suspected at first, as Ask's chat scrolls under a glass composer: `kept_glass`. Wrong: with it off nothing changes.

## 2m. A frame refused for its draws was made whole again each frame

**Measured in Ask at 27f41bb22 (7e2627e21), three rounds: it works.** Of 1,506 chat frames, one was drawn whole and not kept. Its note confirms the guess below: "2 gradients drawn as shader fills, 5 shader fills", by a panel overlay and two panel columns. Median paint is 0.34 M instructions (2.66 M before, 0.62 M today).

Before: Ask's chat scroll (`perf.scroll_rate3`, f9becb47b, three rounds): 913 frames were drawn whole to be kept and then not, for "1098 quads, 0 polyline points, or a shader's draw", seven and more in a row; 141 more for a fading column in a layer of its own. With `kept_frames` off a frame that copies its pixels paints 0.65 M instructions, not 2.68, and the CPU's p95 is 2.1 to 2.7 ms, not 3.0 to 3.5.

- Which draw: not the quads (the limit is 229,376, seven eighths of the 32 MiB vertex buffer, there to leave room for the effects' quads: not raised), nor polylines (none). So a shader fill, or items that don't match their ranges. By reading, the fill is the 24 point gradient over the chat's foot: v0.4.1 draws a gradient of two or three stops along one axis as one (`axis_fill`), where 53700b4ec drew a texture, which can be kept. The note now names the reason and the item, so the next run says.
- What refuses a frame is remembered until it is gone. That was so for items in layers of their own alone, and only until one repainted: a fade does each frame. `KeepBlock` now asks the scene whether one of the items is still there, shows, and is still what refuses (`refuses_keeping`). For a refusal no item answers for (the size), frames wait 120 before trying again.
- A frame refused draws what it needed to, not the whole window.
- Not changed: frames refused for effects or planes still try again. None was seen to loop. And `axis_fill`'s uniforms come from the box's style and size alone, so a kept frame could hold it; it isn't needed for this, and would be a change of its own.
- Tests, `keep_refused.rs`: a scroll under a gradient, one under a fading layer, and a refused frame's drawn pixels.

## 2n. A clear box over a scroll made its copy draw the whole view again

**Measured in Ask at 27f41bb22, three rounds: it works.** The chat scroll's GPU p95 is 1.86, 1.81 and 1.79 ms (6.69, 6.91 and 6.68 before; today 1.10, 1.11 and 1.13), its CPU p95 2.33, 2.40 and 2.50 (3.25, 3.29 and 3.63; today 1.73, 1.72 and 1.88). The new note never appeared. The tester saw no stale pixels: dark, light and see-through.

Before: Ask's chat scroll, with `kept_frames` off too: frames that copied their pixels still drew 61% of the window, one region of 1042x682, the whole chat. The GPU's p95 is 6.2 ms, today's 1.1.

- What decides the region: the frame's damage, and what `copy_blocker` says the copy must repaint. That is each item painted over the view, where it is and where the copy put it. (`flags 4` in the note of repainted nodes is what every scroll sets; it widens nothing.)
- The cause, by reading: `paints` took any clear box with a `decoration` to paint all of its box. 53700b4ec looked at what the decoration holds (`native_view::paints`). Corners alone make a decoration, square ones too, and Ask keeps such a box over the whole page, for the popups of its fields (`Split.activeBox` in `ui/shell.luau`, corners of 0 without a split). So each copy repainted the whole view.
- `shows` now asks for a fill, a border, a shadow outside or inside, a background or an outline that is visible. Corners, a feather, an outline of no width and a clear one show nothing. A clear box with a backdrop blur always counts, as in 53700b4ec.
- New note, when a copy repaints more than a quarter of its view: "scroll @N repaints WxH at x,y of the WxH it copied, for @M (kind) over it". If something else in Ask widens the region as well, it names it.
- Not changed: `QuadStyle::paints_nothing` and the fade bands (`bands.rs`) have the same careful test of `decoration`. There it costs a quad, not a region.
- Tests: `a_clear_box_with_a_decoration_over_a_scroll_view_repaints_nothing` (`copy_blocker_tests`), and `a_scroll_under_a_clear_box_draws_only_what_came_into_view` (`scroll_copy_over.rs`), on the size of the drawn regions.

## 2o. The sidebar's hide and show: where the time goes

**Nothing changed.** From the frames of `perf.gpu_frames` (f9becb47b, three rounds; today's Ask once): CPU without `present`, frames over 0.3 ms.

| | today | port | port, `kept_frames` off |
| --- | --- | --- | --- |
| Ordinary frames, median ms | 1.40 | 1.50 | 1.27 |
| Ordinary frames, p95 ms | 2.76 | 3.62 | 3.81 |
| Paint in ordinary frames, instructions | 2.55 M | 4.01 M | 0.99 M |
| Layout in ordinary frames, instructions | 4.84 M | 2.91 M | |
| Frames a round noted waiting for an upload buffer | no such note | 3 | 10 |

- As it is, the extra is in paint: about 1.3 ms against 0.5 in the slowest tenth, in frames drawn whole and not kept (341), or not walked to be kept for a column in a layer of its own (230). 2m should remove most of it.
- With `kept_frames` off, the ordinary frame is faster than today's. The slow ones are the ten a round that wait for the GPU ("every upload buffer in flight"): median 6.1 ms, 5.0 of it counted as paint.
- Both versions have four upload buffers and wait when all are in flight. 53700b4ec writes no note of it, so whether today's Ask waits as well isn't known, nor why the port would fill them more often (2p has the likely reason).

## 2p. The sidebar's fade draws in a layer of its own

**Settled: groups stay on, and nothing more is changed.** The coordinator's decision: the picture is the more correct one, and without groups a tab switch takes the GPU longer.

What Ask's tests measured at ac1160aaf (Ask 7e2627e21), three rounds each. CPU is p95 without `present`, ms.

| | today | port | port, `opacity_groups` off | limit |
| --- | --- | --- | --- | --- |
| Sidebar, CPU | 1.86, 2.45, 2.91 | 3.90, 3.63, 3.65 | 3.54, 3.85, 3.60 | 3.15 |
| Sidebar, layer frames a round | 1, 1, 1 | 40, 40, 41 | 0, 0, 0 | |
| Sidebar, paint | 0.43, 0.47, 0.47 | 1.06, 1.03, 1.04 | 0.50, 0.59, 0.57 | |
| Space swipe, CPU | 2.28, 1.82, 2.10 | 2.59, 2.72, 2.56 | 2.40, 2.34, 2.25 | 2.50 |
| Space swipe, layer frames | 30, 31, 28 | 110, 107, 109 | 41, 41, 39 | |
| Tab switch, GPU | 8.5, 8.4, 8.3 | 10.5, 9.8, 8.4 | 17.6, 17.6, 17.2 | |

- Proven: the layers are opacity groups (upstream's ccf24743c, #2641). In the sidebar it is `#sidebar_layer`, in the swipe a space's column. Where parts overlap, a fade with groups is right and one without is washed out, as in today's Ask.
- Groups explain the paint and the swipe's miss. **They don't explain the sidebar's**: it misses its limit without them too.
- Not explained: the tab switch's GPU time with groups off.

**The sidebar's layout and update take longer for fewer instructions: no cause in the code.** Frames run at one of two speeds, about 5,000 instructions a microsecond or about 1,600, in every phase alike, and the slow ones follow each other. Of about 150 frames a round over 1 M instructions, 29, 31 and 44 are slow in the port, 2, 7 and 6 in today's Ask. The p95 of the others is 2.17, 2.07 and 2.01 ms in the port, 1.86, 2.20 and 2.36 today. So at the same speed they are equal. Memory or more nodes would slow one phase, not all of them by one factor. It looks like the main thread on an efficiency core; that is a guess, as the frames don't say which core they ran on. Neither version of zgx sets a thread's priority for it.

**A group's layer: no small, safe fix.**

- Opacity alone already doesn't draw it again: `write_effects` only composes, which `a_group_repaints_its_layer_for_what_it_holds_not_for_its_own_fade` pins. In Ask layout runs in the same frames (the sidebar's room, the list's height), and `mark_groups` counts a group as changed when it or anything under it was laid out or moved. Telling "laid out the same" from "changed" would be a new rule in the scene's invalidation. A mistake there shows as a stale picture.
- Straight to Metal: a layer's texture is wgpu's, which tracks its state, and the window's frame reads it in the same refresh. Drawing it around wgpu needs the two put in order by hand, and the direct path assumes nothing of wgpu's is pending. By reading only.
- Both drives stay well inside a 120 Hz frame (8.3 ms).

`zgx inspect switch opacity_groups off` fades each part alone again. A box that is a group already stays one until it is opaque or invisible, so switch before the drive. Two notes name the box: "@N (kind) fades as a group" once as a fade starts, and "a layer's own frame, @N (kind, a group)" each frame. Built without `trace`, the switch is always on.

## 3. Tests changed

- New with 2m and 2n, passing, and four of them fail without the fixes: zgx-gpu `tests/keep_refused.rs` `a_scroll_under_a_fading_layer_is_not_walked_whole_to_be_kept`, `a_scroll_under_a_gradient_is_not_drawn_whole_again_and_again` and `a_frame_refused_draws_only_its_damage`; `copy_blocker_tests` `a_clear_box_with_a_decoration_over_a_scroll_view_repaints_nothing`; `tests/scroll_copy_over.rs` `a_scroll_under_a_clear_box_draws_only_what_came_into_view`.
- New with 2k, passing: zgx-gpu `tests/keep_refused.rs` `a_scroll_copying_its_pixels_is_not_drawn_whole_to_be_kept`.
- New with 2i, passing: zgx-gpu `upload.rs` `a_frame_let_go_twice_does_not_let_go_of_the_next`, and `every_frame_of_a_loop_is_drawn` in `tests/baked_loops.rs`. With 2j, upstream's: one in zgx-gpu `tests/core_text_glyphs.rs`, two in zgx-desktop `accessibility.rs`.
- New with 2h, passing: zgx-gpu `upload.rs` `a_full_ring_waits_for_its_oldest_frame_alone` and `an_idle_buffer_too_small_is_replaced_without_a_wait`; zgx-text `prepared.rs` `a_scale_come_back_to_shapes_nothing` and `texts_put_aside_go_with_the_rest`.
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
- From 53700b4ec, as they were: zgx `tests/drag_drop.rs` `a_drag_outlives_the_keyboard_moving_within_its_window`, and zgx-gpu `tests/present_altered.rs`, **not run**: it needs Windows with a desktop.
- New for 2d: zgx `tests/native_views.rs` `a_view_that_does_not_paint_keeps_its_mount`, and zgx-desktop `tests/native_mounts.rs` (macOS), with AppKit's own views: six ways of not painting, from the start and later, keep one superview and join the window once; a view at two nodes shows at the one that shows; a window whose only view is hidden mounts it, and lets go of it. With ac36e0044's filter put back in the macOS host, it fails at its first step. `a_page_registered_twice_is_shown_by_the_node_that_shows` also checks there is one mount.
- New for 2e: zgx-gpu `src/emoji_tests.rs` edits lines of repeated and mixed emoji for 480 steps at 1x and 2x, moving between them, past what the atlas holds. With the old cells it panics as Ask did (`shelves.rs:213`, index 11 of 11). Its `field_places` (macOS) compares a field's caret, clicks and selection with the drawn glyphs at 1x, 1.5x and 2x, for emoji, skin tones and joiners, CJK and mixed lines, in one line, wrapped, and shown by lines. Also `shared_colour_cells_tests`, `tests/emoji_device_size.rs`, and two in `tests/canvas_text.rs`. **Sharing on Windows and Linux ran only as the old code on macOS, not there.**
- New for 2f, each failing before its fix except where said: zgx `tests/layout_alone.rs` `a_change_under_a_box_not_displayed_is_given_no_box`; zgx-script `ui::a_hidden_rails_rows_change_without_a_box_or_a_frame`, a copy of Ask's settings rail and its highlight, and `ui::a_spring_or_tween_to_a_target_not_finite_ends`. `ui::rows_changed_while_hidden_draw_once_shown_and_scrolled` came after the fix; it fails with `scene.rs`, `scene_layout.rs` and `anim.rs` as they were before 2f. `incremental_layout_matches_a_fresh_one_with_parts_hidden_and_shown` hides and shows parts between random changes; it passed before as well, having no absolute box.
- From 18e4242ba: its two tests in `editor_lines.rs`, written for spans and v0.4.1's cache, asserting the same. New beside them: `a_long_lines_pieces_are_styled_by_their_part_of_its_spans`, `lines_with_room_or_marks_are_not_in_pieces`, and zgx `tests/editor_long_documents.rs` `a_document_of_one_paragraph_shows_a_part_of_it_and_is_one_line`.

## 4. Open

- `ShownFrame::read` waits for the window's frame but not for a loop's sheet just drawn (`shown_pixels` waits for both). By reading; not changed.
- `present_altered`, `present_filter` and closing the last window (2c) need a real Windows, the last with a GPU rather than WARP.
- Direct3D 11 with a driver's filter that has no DLL to know it by (2c). That path has no wgpu swap chain to fall back to: with `NvCamera64.dll` loaded, `presents_filtered` stays true for its new renderer as well. As upstream.
- Light-hinted against DirectWrite's Geist should be looked at on a Windows screen at 100 to 150%, as gpu-rest suggests.
- Windows with Direct3D 11: GPU views look for the low power adapter, while the Direct3D 12 path may choose the high performance one (`power_preference`). As upstream; not changed.
- gpu-rest expects `translated_hlsl_matches` to fail until `blur.hlsl` and `dxbc/blur_*.dxbc` are made again on Windows with FXC (the `d3d11` feature only).

Closed: `emoji`, `cjk_fallback` and `progressive_blur` are listed, and `warm::gated` exists, both by gpu-rest.

- Our `Application::with_early_gpu` warns of an unneeded `mut` on Linux, as in ours. `fetch_update` (`main_thread.rs:100`) is deprecated for `try_update` in 1.99; look at whether 1.95, the minimum, has it before changing it.
- `cargo fmt --all --check` lists 172 places, mostly joined code and vendor's. Left alone; clippy hasn't run.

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

## 6. What ran

**At ac1160aaf, by the coordinator on macOS: zgx 2,281 passed and zgx-gpu 935, none failed.** zgx-gpu, zgx-desktop and all of Ask type-check for x86_64 Windows and Linux; nothing was linked or run there. This is the newest run, and what follows is older.

With 2h, at be3d00858 on an M5 Pro with macOS 27.3.1: zgx-text 134 passed; zgx-desktop 505, without its examples; zgx-gpu 927, and `tests/baked_loops.rs` and `tests/zoomed_layers.rs` failed, without 2h's fixes as well (2i has why). At ece3417ae everything compiled and the benches and `loop_read_probe` ran; the tests were not run again.

With 2i and 2j, at a9a8eea0c on the same Mac: zgx-gpu 929 passed, zgx-desktop 507, zgx-text 134, none failed; `baked_loops` and `zoomed_layers` passed five more times. `upload_wait_bench 120 32` is as before 2i: a burst 25.13 ms (median), its fifth frame 17.60, its sixth 7.39, a lone frame after a rest 17.82.

zgx-script at 000b02ad1, on the same Mac: 1,780 passed, 2 failed. `luau_asserts_follow_debug_assertions` fails inside an Ask checkout, which sets `LUAU_CXXFLAGS`, and passes with it empty. `the_examples_types_files_are_what_zgx_types_writes` found the examples' type files stale; 0b2fede6b wrote them again, and the lib and tooling suites then passed 384 of 384.

**Not run or checked since e82818e14**, which has none of 2h to 2j: the tests of the other crates that draw with zgx-gpu or shape with zgx-text, and Windows' and Linux's type checks. (Since done for Windows and Linux, above.) zgx's own tests can't be reached: it depends on none of the crates changed.

zgx, zgx-gpu, zgx-text, zgx-desktop, zgx-run and zgx-script (marked *) ran at e82818e14, with sections 2c to 2g in. The others ran at ac36e0044. `paste_bench`, there too in a debug build: a megabyte pasted as one paragraph takes 9 ms, its frame 3 ms, and the next key about 1 ms with its frame.

| Crate, on macOS | Passed | Failed | Ignored |
| --- | --- | --- | --- |
| zgx * | 2,241 | 0 | 2 |
| zgx-script, all features * | 1,924 | 0 | 11 |
| zgx-script's native and module tests | 57 | 0 | 0 |
| zgx-gpu, default features, on the GPU * | 925 | 0 | 3 |
| zgx-gpu, no features | 863 | 13 | 3 |
| zgx-text * | 132 | 0 | 0 |
| zgx-components | 44 | 0 | 0 |
| zgx-desktop, with all its examples * | 537 | 0 | 3 |
| zgx-desktop `audio` | 3 | 0 | 0 |
| zgx-run, `audio-all` * | 57 | 0 | 1 |
| zgx-c | 55 | 0 | 0 |
| zgx-3d `gltf` | 118 | 0 | 0 |
| zgx-audio | 183 | 0 | 2 |
| zgx-video | 112 | 0 | 0 |
| zgx-terminal | 108 | 0 | 9 |
| zgx-fx | 20 | 0 | 0 |
| zgx-dom, off the web | 1 | 0 | 0 |
| zgx-module | 0 | 0 | 3 |
| comparisons/workload | 6 | 0 | 0 |
| Doc tests | 65 | 0 | 8 |

The 13 draw PNG and SVG pictures, which zgx-gpu without features doesn't read. They don't ask for the features, in v0.4.1 either.

Checked, not run (`cargo check`, all without errors; Windows' and Linux's workspace and `d3d11` again at e82818e14, the rest at ac36e0044):

| | macOS | Windows (x86_64, MSVC) | Linux (x86_64, GNU) |
| --- | --- | --- | --- |
| Workspace, every target | with `webkitgtk`, `ladybird`, `audio`, `terminal`, `audio-all` | with `webview2`, `audio`, `audio-all`, without zgx-ghostty-sys | with `webkitgtk`, `ladybird`, `audio`, `audio-all`, without zgx-ghostty-sys |
| `d3d11` (zgx-gpu, zgx-desktop) | | yes | |
| The features Ask builds with | yes | yes | yes |

The VM has no MSVC, no Linux C compiler and no pkg-config. A script stood in for the C, C++ and resource compilers, the archiver and pkg-config, making empty files. So Rust's types are checked there; C and C++ (Luau, mimalloc, ring, dbus), linking and versions of system libraries aren't. Without it, the Linux check stops at `psm` and `libdbus-sys`.

Couldn't run: anything on Windows or Linux, `direct_write_glyphs`, `translated_hlsl_matches` and `d3d11_*` (Windows) among it; zgx-dom's tests for wasm; zgx-ghostty-sys, which needs a build of Ghostty.
