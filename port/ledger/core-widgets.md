# core-widgets

`crates/zgx/src`: `widgets.rs`, `compose.rs`, `compose_rich.rs`, `compose_variable.rs`, `compose_drag.rs`, `editor_lines.rs`,
`text_edit.rs`, `rich_text.rs`, `text.rs`, `theme/file.rs`, `theme/scope.rs`, `switches.rs`; `crates/zgx/tests`:
`accessible_label.rs`, `composition_scroll.rs`, `editor/main.rs`, `editor_app_history.rs`. All 122 conflicts are resolved.
**Nothing has been compiled or run** (the brief's rule for this stage): files parse under `rustfmt`, and types, borrows and
names were checked by reading only.

66 fork commits that aren't merges touch this area: 50 the conflicted files, 16 more only files that merged by themselves.
Of the 66: 59 kept (13 of them partly on upstream's mechanism, marked *partly upstream*), 7 upstream already has, 0
dropped outright. The 8 merges that touch it are at the end of section 1.

## 1. Kept

Only the part of a commit in this area's files is described; the rest is in the ledger of the area that owns it.

### Commits touching the conflicted files

| Commit | What it does | Where it lives now |
| --- | --- | --- |
| 7f3caf90b | The engine behaviour Ask relies on: `keeps_focus`, `is_focused`, inherited pointer events | *Partly upstream.* `View::keeps_focus` is a thin wrapper over upstream's `focus_on_press`; `NodeHandle::is_focused` ours; inherited pointer events became `inert` (d279ea24c) |
| d279ea24c | `inert`, `keep_focus` | `compose.rs` `inert`, `inert_when`, calling `InputDispatcher::set_inert` at mount |
| a444c7572 | A script's focus or selection in a handler survives the event's default action | `widgets.rs`: `runtime.hold` around `route` in both dispatches; `NodeHandle::has_focus_within` |
| 0f14d0321 | A presence's box lets the pointer through while what it shows is hidden | *Partly upstream.* `compose.rs` calls upstream's `set_hollow` |
| 210b37ae1 | App steps in a field's undo history; a layout that won't settle no longer closes the app | *Partly upstream.* `text_edit.rs` `HistoryStep`, `push_app_step`; `EditorHandle::push_history`, `View::on_history`. The layout half is upstream's `hold_layout`, see d77d8e4e2 |
| d897d3719 | Drags can wait before lifting | *Partly upstream.* `compose_drag.rs` `on_drag_gated(when, payload)`; the name `on_drag_when` is upstream's now, with another shape |
| f79afc514 | Layout treats float noise as settled | *Partly upstream.* Upstream's `SIZE_NOISE` (1/1024) always; ours, `SETTLED` (1/64), once a frame is past `SETTLE_PASSES` (8) |
| f1994f7f8 | An infinite allocation counts as settled | Upstream has it: `told == now` beside `SIZE_NOISE` in `widgets.rs`. Our unit test stays |
| 90261e319 | A followed scroll view re-pins only when moved, not when its content shrinks | `compose.rs`, the scroll view's pin state; `Ui::after_settled` |
| 7444d7387 | An end-anchored measured list re-pins only when moved, and holds its anchor through a clamp | `compose_variable.rs` `Anchor.held`, `repin`, `wheel_repin`, the settled and waiting clamps |
| dac9764ef | A transcript list keeps built rows a while past its range | `compose_variable.rs` `KEPT_PAST_RANGE` |
| 353e55f4d | Content moving inside a scroll view repaints where the copy carries it | Its test, in `tests/composition_scroll.rs`; the code is core-scene's |
| 736008b81 | Scripts read a trackpad's fingers or momentum | `Ui::trackpad`; `Trackpad::after` in `route` |
| 50b62f09e | Text inputs round their selection by the theme's radius | *Partly upstream.* Upstream's text highlight draws it; `widgets.rs` reads `SELECTION_RADIUS` tracked, so a radius changed alone shows at once |
| 942372032 | A trackpad gesture latches afresh when its fingers touch | Upstream has it: `scroll_gesture(phase)`, called in `route` |
| b11c44528 | A textarea's caret can glide | `caret_glide.rs`, `View::caret_glide`, `draw_glide.place` in `widgets.rs` |
| f26b12161 | Content scrolling under a resting pointer isn't hovered during a trackpad gesture | `freeze_hover` and `thaw_hover` in `route` |
| 300cbe941 | Links light with a rounded fill, not an outline; dashed underlines | *Partly upstream.* `compose_rich.rs` `link_fill`, `TextSpan::active`, `on_click_at`. Dashes are upstream's `LineStyle::Dashed`; `Decoration::dashed` and `is_dashed` are gone |
| 0d7a24c55 | A span's underline can take its own colour | Upstream has it: `TextSpan::underline_color` |
| 036943a4b | A batch's theme writes publish once | *Partly upstream.* `ThemeScope::declare_many`; upstream's `revision()` replaces our `epoch()` |
| 30c11bb63 | Frames answering input draw and show at once | `widgets.rs` `input_stamp`, `Ui::last_input_stamp` |
| e34d6f522 | A long text is cut between characters | Upstream has it: `text.rs` `cut` |
| d77d8e4e2 | A released app keeps running when a layout won't settle | *Partly upstream.* `keep_unsettled_layouts` is ours, thread-wide; what it does is upstream's containment, `hold_layout` |
| 2f4e667c0 | A field keeps its composition when focus leaves or a press moves the caret | `text_edit.rs` `finish_preedit`; blur and press in `widgets.rs` |
| 95f25f41d | Scroll views report a trackpad's stretch | `View::report_stretch`, calling `elastic::report_stretch` |
| 0a53bf1ae | Inputs tell scripts as composition starts and stops | `EditorHandle::finish_composition` |
| 81a406727 | A right-click can pass through a node | `View::secondary_passes` |
| 361f7a83d | Animations out of sight wait for the scene to change | `compose.rs` `sweep_mask`, on `scene::changed_since` |
| 2d4b1de23 | Rich text is cheaper to build and to scroll | *Partly upstream.* Upstream's `observed` watches a paragraph's bounds in place of our lazy watch |
| 1be760691 | A measured list hidden keeps its rows for when it shows again | *Partly upstream.* `compose_variable.rs` returns early when hidden; upstream's `last_length` replaces our `placed_count` |
| 6373d7947 | `aria_hidden` follows a state or function | `View::accessible_hidden_when` |
| 9d91265ab | Observers hear only what changed, their bounds worked out together | Upstream has it: `Observed`, `ScrollAnchor`, `world_bounds_kept` |
| 4246bbc7e | A long content names its element once a frame, only while assistive technology reads | `compose.rs` `NAMED_AT_ONCE`, `name_deferred`; `Ui::refresh_names` |
| 55c509776 | Waiting names are worked out before typeahead or the inspector reads them | `Ui::refresh_names`, `typeahead.rs`, `compose_virtual_keyboard.rs` |
| ddaed18d4 | A measured list scrolled builds only the rows the scroll brings in | `compose_variable.rs` |
| efbf27bd4 | Tests for moved rows and waiting names | `compose.rs` tests |
| 263f59b20 | Scrolls move by refresh; apps can hold work back (macOS) | Its switches in `switches.rs` |
| e7f0ff055 | Paint too faint to see stays on the base plane | `switches.rs` `FAINT_NATIVES` |
| 86c952295 | A frame reaches the window server as it is handed over | `switches.rs` `COMMIT_NOW` |
| ee04173a3 | The same change as e7f0ff055, on another branch | `switches.rs` `FAINT_NATIVES` |
| 186cfd901 | A scroll frame held up past its refresh starts at once | Its switch in `switches.rs` |
| 0615b7006 | A scroll follows its display's own refreshes | Its switches in `switches.rs` |
| cfb8146a1 | An editor's line cache is freed with the editor | Upstream has it: 94d6c6de5, `editor_lines.rs` |
| c0432762d | On Windows, the dots in a name end its words | `text_edit.rs` `DOTS_END_WORDS`; `dictionary_word`'s fallback in `widgets.rs` |
| 9c4683b62 | Visual word movement borrows its line's text | `text_edit.rs` `words`, `word_parts` |
| 1e84272c1 | Elements take and drop a layer shader at runtime | `NodeHandle::set_layer_shader` |
| 7f5524bfe | Visibility observers hear only a change | Upstream has it: the frame preparation in `widgets.rs` |
| 5c6219b87 | Idle pointer moves skip preparation; hover refreshed only when touched | *Partly upstream.* `layout_clean_for_pointer_move`, `has_pending_frame_work` ours; hover is upstream's `hover_due` |
| 6b7558d4e | Hidden progress sweeps stop | *Partly upstream.* Upstream's `sweep_progress` moves it; waiting while hidden is ours |
| a9ee1c396 | Backdrop blurs ramp from chosen sides | `compose.rs`, `compose_style.rs`, with core-scene's `BlurFade`, `BlurSide` |

### Commits touching only files that merged by themselves

Each file was compared with ours: no line of these commits is lost.

| Commit | What it does | Where it lives now |
| --- | --- | --- |
| 59fd8f3f9 | An absolute image pinned by both insets takes their size | `compose_style.rs`, `tests/composition_image_fit.rs` |
| 1a342bc9b | A field's context menu takes the app's language | `editor_menu.rs`, `editor_spell.rs`, `i18n.rs` |
| c86222e28 | A press keeps the hovered cursor | `cursor.rs` |
| 1d5c8f429 | Cache cleanup and process selection avoid redundant walks | `process.rs`, `examples/process_bench.rs` |
| 5f1221c44 | Windows process families | `process.rs`, `process/platform.rs`, `process/windows.rs` |
| 93474314d | GPU counters bound to the sampled process | `process.rs` |
| 59014897f | Process family measurements | `process.rs`, `process/platform.rs`, `profile.rs` |
| 43b12feb8 | Empty idle profile frames skipped, no double zoom layout | `profile.rs`, `zoom.rs` |
| 7a49f7d36 | Windows: profiling counts the UI thread's cycles | `profile.rs` |
| c7057d7e4 | `ui.native` | `terminal.rs` |
| 756d3cc01 | A disabled node keeps its ancestors hovered | `tests/hover_subtree.rs` |
| 6b74325ad | A layer's move damages its ink | `tests/moving_layers.rs` |
| a0992fe2a | An AppKit drag drops on a page only where it shows | `tests/native_pointer.rs` |
| 13f0509ad | A drag with files or text drops on a page in its own window | `tests/native_pointer.rs` |
| 644ae7db1 | Mid-ramp blur fidelity | `tests/progressive_blur.rs` |
| af05bba76 | Tighter directional blur damage | `tests/progressive_blur.rs` |

### Merges

99bc28e4d, 74723fc8c, ae836c4e3, b2685b7d0, d67a89f0a, 62c69dd78, 8eca034bc and 9c502894c. Only ae836c4e3 has a hunk of its
own in this area (the length of `switches::ALL`, now 11); the others only join commits listed above.

## 2. Choices

**Something is lost or looks different**

- **A selection over several lines is one joined shape** (upstream's highlight), where ours rounded each line apart. Our
  test of the old drawing, `a_selection_rounds_each_line_by_the_theme_radius`, is now
  `a_showing_selection_takes_a_new_theme_radius_alone`: the shape it measured no longer exists.
- **Dashed underlines** are upstream's. The same as ours for a 1-point underline at 1x and 2x; from 3 device pixels thick
  the dashes are 2:1, not 3:2.
- **A progress sweep runs at up to 60 a second** (upstream), not our 30. It costs more while one shows.
- **A layout that won't settle is reported once per trouble** through upstream's `issues`, not every five seconds on
  stderr. The message still gives each node's position, told size and current size.
- **`keep_focus` areas holding something focusable**: upstream's rule leaves focus alone there, ours let the inner thing
  take it. In Ask (`origin/canary`) only the attachment chip's × is affected (`ui/features/composer/attachments.luau:390`),
  and it now leaves the caret in the composer. No text field sits in such an area, so nothing needs restoring.
- **Undo and redo with nothing left** no longer swallow the key: it goes on to the app (upstream).

**Ours over upstream's**

- **A link's fill, no outline** (300cbe941), in place of upstream's focus ring. Upstream's
  `a_links_focus_ring_shows_from_the_keyboard_not_a_click` stays as our `a_links_focus_fill_shows_..`.
- **A press keeps what was composed** (2f4e667c0). Upstream's `.._cancels_composition_..` test stays as our
  `.._commits_composition_..`.
- **Changes within 1/64 count as settled after 8 passes**, beside upstream's 1/1024: past 16384 points neighbouring
  floats are already 1/512 apart, so a long chat could never settle by upstream's measure alone.
- **`keep_unsettled_layouts` stays** as the thread-wide form of upstream's `contain_layout_feedback`.
- **A held layout still runs waiting after-layout and after-settled callbacks**, and lays out what they change. Upstream
  returns without running them.
  *Changed since (compile.md): only the after-settled ones run.*

**Upstream's over ours, nothing lost that I know of**

- Frame preparation (`prepare_for`, `held`, `hover_due`) is upstream's; `WAS_UNSETTLED`, `UNSETTLED_PASSES` and
  `report_unsettled` are gone.
- `MovedAbove` and `selection_mark` are gone, and with them the unit test
  `bounds_worked_out_together_are_those_worked_out_apart`; upstream's `world_bounds_kept` has its own equality tests.
- `a_cache_dropped_lets_its_highlighter_go` tested our cache's internals. `a_dropped_editor_lets_its_highlighter_go`, in
  `tests/composition_editors.rs`, checks the same through the editor.

**New**

- `on_click_handled_at` and `on_drag_gated`, for script-node.
- `EditorHandle::undo` and `redo` (new upstream) tell `on_history` of app steps, as the keys do
  (`undo_from_the_handle_tells_the_app_of_its_steps`).
- An input method's answer never joins an app step in the history (`an_answer_never_joins_an_app_step`).

## 3. Needs from others

- **script-node, script-rest, gpu-core, desktop-app, core-scene**: nothing. Every name their ledgers ask of these files
  exists with the signature they give.
- **At integration**: take script-node's `lower.rs` and gpu-core's `text.rs`. This branch's copies still call
  `.dashed()` and `is_dashed()`, which no longer exist, so this branch can't compile alone.
- **Tests**: `explicit_spacing_bypasses_legacy_callbacks_without_losing_metrics` (`scene.rs`) and
  `links_and_buttons_inside_click_and_a_drag_from_one_selects` (`tests/selectable_text.rs`) were in the base and ours, and
  are not in v0.4.1. core-scene followed upstream; its ledger doesn't mention them.

## 4. To test

1. Read a long chat while a reply streams: scrolled up it stays put, at the end it follows, and a wheel down at the end
   follows again. No jump as rows arrive, shrink or are first measured.
2. Switch chats and tabs, and hide and show a chat: rows are there at once, at the same place.
3. Composer: type, paste many lines, select across lines, add chips; the caret glides and never lags or doubles.
4. ⌘Z and ⇧⌘Z in the composer through typing and removed attachments, in order; then with nothing left to undo.
5. Japanese or Chinese input: click elsewhere in the field, then elsewhere in the window; the composed text stays.
6. A release build with a layout that won't settle: the app stays open, the last layout shows, the log says it once.
7. Trackpad scrolling: rows aren't hovered while it moves and are when it ends; stretch at both ends; a new gesture over
   another scroll view scrolls that one.
8. Links in a reply: fill on hover, from the keyboard and when active, no outline; right-click opens the link's menu.
9. Buttons, menus and the password card leave the caret in the field; closed menus let clicks through.
10. Tab and file drags that wait before lifting.
11. Change the theme while a selection shows: colour and radius change at once.
12. Progress bars and shimmers stop costing anything when hidden, and move again when shown.
13. Long names and titles truncate to an ellipsis, past the longest word too; emoji and CJK aren't cut in half.
14. VoiceOver on and off with a long chat open: names are read. On Windows, ctrl-arrow stops at the dots in a file name.

## 5. Unsure

- **Types and borrows everywhere**, `crates/zgx/src/widgets.rs` most: nothing was compiled.
- `widgets.rs:7238` `hold_layout` and `:7190` `finish_settling`: it prepares, finishes, then prepares again. The order is
  my reading of both sides. A callback that changes layout every time is bounded, but costs a pass each frame.
- `widgets.rs:2888` and `:3065`: `SETTLED` beside `SIZE_NOISE`. A real move under 1/64 of a point after 8 passes isn't told
  until the next frame that moves it further.
- `widgets.rs:6088` `layout_clean_for_pointer_move`: a missed condition would show as hover or a click one frame behind.
- `widgets.rs:9189`: a caret drawn by the host (`Ui::native_caret`) with `caret_glide` on; each step moves its place.
- `compose.rs:1320` `follow_end`: a view given an offset before its first layout still ends up pinned to the end. The same
  in both parents, so not from the port.
- `compose_rich.rs:793` `LINK_FILL_PAD`: in a paragraph with a menu a link's box is 3 by 1 points larger than its words, so a
  right-click just outside the words counts as on the link.
- `ui/features/handle/grip.luau:280` in Ask: a `keep_focus` area I read only in part.
