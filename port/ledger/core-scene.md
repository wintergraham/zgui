# core-scene

`crates/zgx/src`: `scene.rs`, `input.rs`, `input_drag.rs`, `selection.rs`, `reactive.rs`, `decoration.rs`,
`semantics.rs`, `native_view.rs`, `web_view.rs`, `style.rs`, `platform.rs`, `elastic.rs`, `lib.rs`; `crates/zgx/tests`:
`cursors.rs`, `elastic_scrolling.rs`, `layout_automatic_minimum.rs`, `native_views.rs`, `paint/main.rs`,
`scroll_latching.rs`, `selectable_text.rs`. All 97 conflicts are resolved. Nothing has been compiled or run (the brief's
rule for this stage): the files parse under `rustfmt`, and types were checked by reading only.

93 fork commits touch these files, 13 of them merges. Of the other 80: 71 kept (12 of them partly on upstream's
mechanism, marked *partly upstream*), 9 upstream already has, 0 dropped outright.

## Public items

Every `zgx::` path Ask's Rust names on `origin/canary` (57 written in full, plus its `use zgx::{..}` lists, read
2026-12-26) that falls in these files is still there under the same name.

**Survive under our name** (upstream has no counterpart)

- `scene`: `STALE_NODE`, `BlurFade`, `BlurSide`, `changes`, `changed_since`, `set_mirror_physical`;
  `Scene::{active_bounds, blur_fade, set_blur_fade, can_cull_backdrops, fade_revision, has_pending_changes,
  has_visible_backdrop_blur, image_ids, image_revision, needs_layout, plane_revisions, popup_has_backdrop_blur,
  prune_revision, visible_blur_bounds}`.
- `input`: `Trackpad::{of, buffered_motion_age, with_buffered_motion}`, `answer_now`, `answers`,
  `EventContext::capture_pointer_on_move`, `NodeInput::{inert, secondary_passes}`, `InputDispatcher::{set_inert,
  try_receives_pointer, cursor_role_node, hover_cursor_at, blur_keeping_pointer}`.
- `reactive`: `defer`, `hold`. `decoration`: `FillShader::layer`, `made_shaders::{Made, after, wait_after, wake}`.
- `native_view`: `paints`, `paint_bounds`, `PlaneSplit::{native_at, overlay_boxes, passes_pointer}`, placement `fade`, `seen`.
  `web_view`: `native_view_when`, `ptr_eq`. `lib`: `process`. `style`: `Styles::{blur_fade, bg_shader_image}`.

**Renamed or replaced**

| Ours | Now |
| --- | --- |
| `NodeInput.keeps_focus` | `InputDispatcher::set_keeps_focus`, `View::focus_on_press(false)` (upstream) |
| `NodeInput.hollow` | `InputDispatcher::set_hollow` (upstream) |
| `NodeInput::passes(scene, id)` | private `State::passes` (upstream) |
| `InputDispatcher::end_scroll_latch` (crate) | `scroll_gesture(phase)` (upstream) |
| `Scene::shows_cursors` | `Scene::has_cursors` (upstream, crate only) |
| `elastic::report(ui, root, out)` (crate) | `elastic::report_stretch`; upstream has another `report` |

**Gone from the public API**: `Scene::cursor_over` and `Scene::displays_content` are crate only (nothing outside `zgx`
or in Ask used them). `Scene::{hit_test_until, hover_touched, clear_hover_touched}` and `InputDispatcher::{hit_targets,
hover_hit}` (all crate only) are deleted.

**Signatures upstream changed**: `NodeKind::Text.text` is a `TextStr`, not `Arc<str>`; `Scene::{set_font_text_measurer,
set_font_min_content_measurer}` closures take `&TextStr`; `InputEvent` gained `PointerMotion` and `PointerLockChange`;
`NativeContent` gained `Glass`. No upstream public item is missing.

## 1. Kept

| Commit | What it does | Where it lives now |
| --- | --- | --- |
| 7f3caf90b | Engine behaviour Ask relies on: inert nodes, page views taking the pointer | `receives_pointer`, `try_receives_pointer`, `set_inert` (input.rs), `route` (native_view.rs), input_drag.rs |
| c7057d7e4 | `ui.native`, host-provided native views | `native_view_when`, `ptr_eq` (web_view.rs), native_view.rs |
| bac6e2de4 | Drags arm before press handlers capture (its test) | tests/native_views.rs |
| d279ea24c | `inert`, `keep_focus` | `set_inert` (input.rs); *partly upstream*: keeping focus is `press_keeps_focus` |
| 345c264c8 | Truncated text shrinks past its longest word | upstream has it: `cuts_text` (scene.rs); our test kept |
| a444c7572 | A handler's focus or selection survives the default action | `defer`, `run_deferred`, `hold` (reactive.rs) |
| 48781cfe6 | Work deferred outside an event waits for its batch or flush | `defer`, `HeldEffects` (reactive.rs) |
| 7bc39bc2d | A press through a child keeps the pointer | `capture_pointer_on_move`, `State.capture_on_move` (input.rs), beside upstream's `capture_fills` |
| 023c4a6b4 | Windows child windows as native views | native_view.rs |
| 12cf55a1e | Rename to zgx | upstream has the names |
| d57dd22a9 | A bordered node clips its children at its padding box | upstream has it: the clips in scene.rs |
| b615fe586 | Unlimited frames (here: a rounded rect's `feather`) | native_view.rs |
| 0f14d0321 | A hidden presence's box lets the pointer through | upstream has it: `State.hollow`, `Scene::displays_content`; our tests kept |
| e0147742e | An event whose target was removed is dropped | `stale_target`, `forget_removed` (input.rs) |
| d897d3719 | Nodes hear layout places; moved rows slide | bounds observers in scene.rs |
| 6d010d5e3 | A trackpad's sideways jitter stays with the list | upstream has it: the main axis in `EventContext::scrolled` (input.rs); our tests kept |
| 353e55f4d | Content moving in a scroll view repaints where the copy carries it | the scroll moves in scene.rs `flush`, damage grid included |
| 736008b81 | Trackpad phase for scripts | `Trackpad`, `Trackpad::of`, `after` (input.rs) |
| 13f0509ad | A drag of files or text drops on a page in its window | `PlaneSplit::native_at` (native_view.rs) |
| 59014897f | Process family measurements | `pub mod process` (lib.rs) |
| 942372032 | A trackpad gesture latches afresh when fingers touch | upstream has it: `scroll_gesture` (input.rs); our tests kept |
| 20c9cf8ae | Window snapshot, shader fills that sample an image | `Background::ShadedImage` (decoration.rs), `bg_shader_image` (style.rs), platform.rs, scene.rs |
| b11c44528 | `caret_glide` | `mod caret_glide` (lib.rs) |
| f26b12161 | Content scrolling under a resting pointer isn't hovered | `freeze_hover`, `thaw_hover` (input.rs) |
| 4e6880a61, 50d7f5518 | Hit proofs prune subtrees that only moved (one change, two commits) | `hit_outside` (scene.rs); *partly upstream* |
| 7986b7c48, 4360f449d | Local transforms skip the trigonometry of zero parts (two commits) | `LocalTransform::flat` and callers (scene.rs) |
| e6a0fd0b3, 584d8a32f | `leaf_damage` takes box and translation (two commits) | upstream has it: `damage_moved_leaf` (scene.rs) |
| 4a2f2159b, b7e0596a7 | A moved leaf damages both places in one pass (two commits) | the move with a fade: `write_transform_and_effects` (scene.rs); *partly upstream*: `damage_moved_leaf` |
| ba2c3f128, d41cca1c1 | A box resized in place damages its own paint (two commits) | `keeps_children`, `arrange` (scene.rs) |
| 036943a4b | A batch's theme writes publish once | `batching`, `before_flush` (reactive.rs) |
| 6b74325ad | A layer's move and effects damage its ink | `damage_layer` and the four setters (scene.rs) |
| c86222e28 | A press keeps the hovered cursor; hover sees through layers | `cursor_at` (input.rs); *partly upstream*: `with_hits`, `own_cursor` |
| 030b316bc | A click ends a wheel gesture's latch | `dispatch`, any button (input.rs); *partly upstream* |
| ece05fd1c | **Windows** paint the pointer passes blends over a native view | `passes_pointer`, `overlay_boxes` (native_view.rs) |
| d77d8e4e2 | A released app survives a stale node | `STALE_NODE`, and `stale()` panics with exactly it (scene.rs) |
| 269d3fa0d | A press shows the cursor hovering showed, whoever captures | `press_hit`, `press_target`, `cursor_role_node`, `cursor_at` (input.rs) |
| 4eb52a2d0 | Backdrop blur ramps over native views | placement `fade` (native_view.rs) |
| 4975c1c19 | A press on a control in selectable text ends with its release | selection.rs |
| 45dbd76a1 | Shader fills compile off the frame | `made_shaders` (decoration.rs) |
| 95f25f41d | Scroll views report their stretch | `report_stretch` (elastic.rs) |
| a52680643 | A mouse wheel moved onto another view scrolls it at once | the un-phased latch rule in `dispatch` (input.rs); *partly upstream* |
| 81a406727 | A right-click passes through a node | `secondary_passes` (input.rs) |
| 3f359f78a | A scroll whose handler removes its target stretches nothing | elastic.rs |
| a8689cd77 | Truncated text's carets stay inside its text | scene.rs, the caret functions |
| a065b976e | Content that won't draw no longer ends the app | the caret's `text.get(..)?` (scene.rs) |
| 195e799cb | Shaders compiled ahead | `made_shaders::{Made, after}`, `FillShader::layer` (decoration.rs) |
| 361f7a83d | Animations out of sight wait for the scene | `changes`, `changed_since` (scene.rs) |
| 776b8a464 | **macOS** a lost release stops selecting | `PointerCancel` arm (selection.rs) |
| 144427822 | Right-to-left mirrors physical edges | `set_mirror_physical`, `laid_out_style` (scene.rs) |
| 1a342bc9b | Field menus in the app's language | lib.rs |
| 756d3cc01 | A disabled node keeps its ancestors hovered | `pointer_targets`, `hover_target` (input.rs) |
| f35a303d8 | **Windows** a press survives the keyboard moving to a child window (ASK-507) | `blur_keeping_pointer` (input.rs) |
| a4a8eb0a5 | Blur damage culling | `visible_blur_bounds`, `has_visible_backdrop_blur`, `blur_sample_rect` (scene.rs) |
| 4246bbc7e | Long names worked out once a frame | `defer_name`, `names_due` (semantics.rs) |
| 5a96a26c4 | Hit tests stop early; unseen damage, escapes and visibility skip | `paints_outside`, `escaped_stays` (scene.rs); *partly upstream*: memoised `with_hits` for the early stop |
| 55c509776 | Waiting names are ready before typeahead or the inspector | semantics.rs |
| 34ec9fa78 | A row that only moves carries what it holds | `shift`, `escaped_stays` (scene.rs) |
| 4486f723f | Its ink again when a farther block holds part of it | `shift`, `drop_kept_ink`, `escaped_stays` (scene.rs) |
| efbf27bd4 | Tests for those two | scene.rs tests |
| e7f0ff055, ee04173a3 | Paint over a faint native view stays on the base plane (two commits) | `NativePlacement::seen` (native_view.rs) |
| 396c201f3 | Scene lists pruned with their nodes | `kill`, `free_subtree` (scene.rs) |
| e98bd6f92 | An app asks for its frame after input it didn't hear | `answer_now`, `answers` (input.rs) |
| d75bf896d | An empty box doesn't stop a scroll copy | `pub fn paints` (native_view.rs) |
| 1ed473ee1 | A still thing over a scroll view repaints alone | `pub fn paint_bounds` (native_view.rs) |
| 3f2b29e48 | Folding text in a list row no longer selects the row (ASK-714) | `mounted_row`, `text_in_row` (selection.rs); *partly upstream*: its `revive` |
| c0432762d | **Windows** dots end words | `text_edit::words` in selection.rs |
| 477e1d085 | Text changing under a resting press is not dragged over | upstream has it: `slop` (selection.rs); our tests kept |
| 4e009aca2 | Age of buffered trackpad motion | `BUFFERED_MOTION`, `buffered_motion_age` (input.rs) |
| 7f5524bfe | Retained rendering, blur culling, layout stops | `display_none` stops, fades, revisions, `is_allotted_boundary` (scene.rs), native_view.rs |
| 5c6219b87 | Input and scene hot spots | listener routes, `needs_layout`, `has_pending_changes`; *partly upstream*: hit cache and hover tracking, see Choices |
| 6b7558d4e | Hidden fades ignored; shader waits park | `has_overflow_fades` (scene.rs), `wait_after`, `wake` (decoration.rs) |
| ab7b91890 | A button shrinking under its press takes the click | `press_transforms`, `press_targets` (input.rs), `hit_test_held` (scene.rs); *partly upstream*: its hit walk |
| a9ee1c396 | Backdrop blurs ramp from chosen sides | `BlurFade`, `BlurSide` (scene.rs), `blur_fade` (style.rs) |
| af05bba76 | Directional blur damage is its `sample_bounds` | `blur_sample_rect`, the blur regions in `flush` (scene.rs) |

Merges: 9c502894c, 8eca034bc, 62c69dd78, 6e7a2a043, 934f275c3, 70a8bed2a, 654a23ff7, 40b038ced, ae836c4e3, 93792b2c7,
ce3397297, 99bc28e4d, 37d68c66b. What they joined is in the rows above. Their resolutions were read as part of our tip,
not one by one.

## 2. Choices

- **Keeping focus.** Upstream's rule wins: nothing pressed inside a keeping node takes focus, a focusable child included.
  Ours let a focusable child take it.
- **Drag selection starts later.** Upstream's 4-point slop replaces our "only if the text changed" check, so a selection
  starts 4 points into a drag. Our slide test in `selectable_text.rs` now expects nothing at 21.5 and "r" at 22.5.
- **Axis tie.** At exactly equal wheel deltas a horizontal view keeps the event (upstream's rule).
- **Hit testing.** Our early-stopping walk and one-entry cache are replaced by upstream's remembered hits. A first test at
  a point now collects every hit there.
- **Hover after layout.** Our `hover_touched` bounds are replaced by upstream's `refresh_hover_moved`.
- **`damage_layer`** uses the layer's ink only if no drop shadow, bleeding layer shader, popup or pending children exist.
  Upstream works shadow ink out at the flush, so an earlier read would be short. Otherwise it walks the subtree.
- **Layout stops.** Upstream's `is_layout_boundary` stays as it is; our wider rule (percent sizes, clipped flex panes) is
  an addition, `is_allotted_boundary`. It also passes over snapped and zoomed boxes, which upstream lays out specially.
- **`clear_of_blurs`** (which part of a scroll can be copied) is upstream's. It ignores which sides a blur ramps from, so
  it may copy less than ours did.
- **Zoom in held hit tests.** Upstream's `hit_test_targets` left the zoom out of the transforms it is given; ours adds it.

## 3. Needs from others

**core-widgets**

- `widgets.rs`, `route`'s `ScrollGesture` arm: `self.input.scroll_gesture(phase)` in place of `end_scroll_latch()`, then
  upstream's paging and elastic calls, then our `Trackpad::after` with `trackpad.set`, and `freeze_hover()` or
  `thaw_hover(&self.scene)`. The mouse-wheel latch rule relies on `freeze_hover` for `Began` and `MomentumBegan`.
- `widgets.rs`: `forget_removed(&self.scene)` takes the `RefCell`. `hover_touched` and `clear_hover_touched` are gone;
  use upstream's `hover_due` and `refresh_hover_moved`.
- `widgets.rs`: keep `LAYOUT_FEEDBACK` and `keep_unsettled_layouts(bool)`.
- `compose.rs`: at mount, `input.set_keeps_focus(root)` and `input.set_hollow(root)` in place of
  `options.keeps_focus` and `options.hollow`. Keep `options.secondary_passes` and `input.set_inert(root, ..)`.
  `View::report_stretch` calls `crate::elastic::report_stretch(ui, root, out)`.
- `switches.rs` still has its conflict at `ALL`. It should hold 11: `SCROLL_COPY`, `REFRESH_GRID`, `PARTIAL_REPAINT`,
  `COMMIT_NOW`, `SCROLL_TIMER`, `SCROLL_DUE`, `SCROLL_FIRST`, `CATCH_UP`, `EXACT_GRID`, `FAINT_NATIVES`, `BAKED_LOOPS`.
- `text_edit.rs`: keep `pub(crate) fn words(text: &str) -> impl DoubleEndedIterator<Item = (usize, &str)>`.

**gpu-core**

- `Scene` offers our `visible_blur_bounds`, `has_visible_backdrop_blur`, `popup_has_backdrop_blur`, `can_cull_backdrops`,
  `image_ids`, `image_revision`, `prune_revision`, `fade_revision` and `plane_revisions` beside upstream's
  `resource_changes`, `has_blur_filter` and `reads_window_within`. `has_backdrop_blur` counts only blurs that show, plus
  shaders reading the backdrop.
- Layer shaders reach `made_shaders` through `FillShader::layer`; upstream's `declare_layer_shader` is separate and stays.

**script-node, desktop-app**: every name both ledgers ask of this area exists with the signature given, `cursor_at` with
269d3fa0d's press behaviour included. `profile::has_frame_work` is there too.

## 4. To test

1. Click a toolbar button or a suggestion while the address bar or composer has the caret: the caret stays.
2. Click, type and scroll in a page: the keyboard goes to the page, and back to the bar when it is clicked.
3. Scroll the sidebar and flick, then move onto the page or click: a wheel changes view at once, a trackpad flick doesn't,
   a click stops it. Rows don't light up as they pass under the pointer.
4. Menus, popovers and dialogs: the page and controls behind them take no clicks or hover, and hidden ones block nothing.
5. Scroll past the end of a list: it stretches and springs back.
6. Close, reorder and open tabs quickly: no smears or leftover pixels where rows moved, in glass and blurred areas too.
7. Type in a chat in split view: the other pane doesn't move, and a pane whose content grows still lays out right.
8. Press a button that shrinks when pressed, at its edge: the click counts.
9. Select text in an answer while it streams or a section folds: only what was dragged over is selected.
10. Long tab titles end in an ellipsis and shrink with the sidebar; edge fades show only when content runs past.
11. The hand or grab cursor stays through a press and a drag.
12. Bars with a one-sided blur ramp: no hard edge, and it updates as the page scrolls under it.
13. **Windows** hold a press while focus moves into a page (ASK-507): the press finishes.

## 5. Unsure

- `scene.rs` `is_allotted_boundary`: new in this combination. If one of upstream's tests that count layout nodes or passes
  fails, look here first; removing its call in `stops_layout` leaves upstream's behaviour, at the cost of
  `retained_frame_clipped_flex_and_resource_changes`.
- `scene.rs` `damage_layer`: that the ink is settled when a setter reads it. Smears around moving layers point here.
- `scene.rs` `shift` beside upstream's own shortcuts for moved nodes: both keep ink, and only reading says they agree.
- `scene.rs` `blur_sample_rect`: under a transform it takes the whole box, not the ramp's `sample_bounds` (as before).
- `scene.rs` `has_backdrop_blur`: false for a hidden blur, where upstream says true. An upstream test may expect true.
- `input.rs` `dispatch`: `freeze_hover` (ours) with upstream's hover refresh after layout; the order is set in `widgets.rs`.
- Borrows and types across the 13 source files: nothing here has been through the compiler.
