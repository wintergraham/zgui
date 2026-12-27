# desktop-shell

`crates/zgx-desktop` except desktop-app's files, `vendor/winit`, `vendor/accesskit_macos`, `docs/`. 104 conflicts in 28 files, all resolved.

Not compiled and no test run: checked by reading, by `rustfmt --check` (every changed Rust file parses), and by scripts (conflict markers, each fork commit's lines against the result, git's own merges against our side's diff).

107 fork commits touch these files: **98 kept, 9 found upstream, 0 dropped whole**. Three lose a part, under Choices: 331407a0b, 5c6219b87, 6c2190d1c. Merge commits add 12 lines of their own, all docs or comments. All are here except the panel's two notes in winit's `ZGX_PATCH.md`, which are rewritten as items 25 and 26.

## 1. Kept

Paths are under `crates/zgx-desktop/src` unless they say otherwise. A platform in bold is the one the fix is for; none means all. "(docs)" means only the documentation is in this area.

| Commit | What | Where it lives now |
| --- | --- | --- |
| 68f0ff0af | **Windows** touchpad scrolls in phases | `touchpad.rs`, `native_host/dcomp.rs` (`DM_POINTERHITTEST`) |
| ec348a37b | **Linux** a selection the embedded engine owns is read ahead, off the UI thread | `clipboard.rs`, `x11_selection.rs`, beside upstream's `Backend::Memory` |
| 06bcc6039 | **Windows** an app-managed backdrop and margins are left alone | `window_chrome.rs` `win::set_opaque`: returns when the window has no zgx glass |
| a9ee1c396 | Backdrop blur ramps from chosen sides (docs) | `properties.md`, `scripting.md` |
| f82fd35ec | **macOS** a window covered by another app's doesn't hover | `popup_window.rs` `covered` |
| a369ed628 | **Windows** no retained buffers under NVIDIA's Game Filter (docs) | `docs/windows.md` |
| 6b7558d4e | **Windows** **macOS** idle GPU: opaque windows drop their backdrop, popups let go of memory, glass follows the active window | `window_chrome.rs` (`opaque`, `shown_glass`, upstream's `frost`), `popup_window/win32.rs`, `presentation_retry.rs`, `native_host/child.rs` |
| 5c6219b87 | **macOS** cheaper VoiceOver check and accessibility walk | **Upstream has it**: `accessibility.rs` incremental `Walk`; our 1 s cache is gone (Choices) |
| 1e84272c1 | Layer shader taken and dropped at runtime (docs) | `events.md` |
| 3913a8f76 | **Linux** the X11 keyboard child, exposed | winit `platform/x11.rs` `keyboard_window`, `KEYBOARD_WINDOWS` |
| 95ec2cf20 | **Windows** focus stays on the page when a closing tab's input goes | `native_host/child.rs` |
| 823416726 | **Windows** a page handed the keyboard keeps it | `native_host/child.rs` |
| 931c62bc3 | **Linux** the same under X11 | `native_host/x11.rs` |
| e05b10991 | **Windows** a page handed the keyboard keeps it | `native_host/child.rs` |
| 3c0340fd4 | `hold_frames` | `main_thread.rs` |
| 471e345ff | **Windows** a focused node going away leaves the native view its keyboard | `native_host/child.rs` |
| 87ba3d015 | **Linux** window snapshot, children included | `window_snapshot_linux.rs`, `platform.rs`; its `file_dialog.rs` cfg change is covered by upstream's file |
| 1cbf2cb5b | **Linux** the keyboard is the window's own wherever the pointer is | winit x11 `event_processor.rs` (`keyboard_owner`), `window.rs`; `native_host/x11.rs` |
| bb500e13a | **Linux** rounded corners and cut-outs | `native_host/x11.rs` |
| 6ce8352ea | **macOS** a menu action knows its shortcut is held | `app_menu.rs` `current_key_held`; `platform-services.md` |
| 04f4b4c85 | **Windows** test for the wider corner | `windows_caption.rs` tests |
| ee68a65d9 | **Windows** frameless corners reach 16 points | `windows_caption.rs` `RESIZE_CORNER`, `Geometry::hit`; ours in `window_chrome.rs` is gone with upstream's move |
| 915542dd7 | What a host needs to relay another process's scripts | `main_thread.rs` |
| 6beab3d12 | Says when the main thread is drawing | `main_thread.rs` `drawing` |
| ee04173a3 | **macOS** paint too faint to see stays on the base plane | `native_host/macos.rs` |
| 86c952295 | **macOS** a frame reaches the window server as handed over | `native_host/macos.rs` `commit_now` |
| e7f0ff055 | **macOS** paint too faint to see (first landing) | `native_host/macos.rs` |
| 263f59b20 | **macOS** apps hold work back during a scroll | `main_thread.rs` `scrolling`, `set_scrolling` |
| 9955c7553 | **macOS** files another app writes after the drop | winit `window_delegate.rs` |
| 450b198c7 | Monitor lists the tabs of a process | `examples/zgx_monitor*`, on upstream's data shapes |
| a6aabe092 | **macOS** panel key handling compiles | winit `window.rs`, `window_delegate.rs` |
| ba5e4df95 | **macOS** a panel that takes keys without activating the app | winit `WinitPanel`, `with_panel`, `NSPanel` feature; `window_info.rs` |
| 7cab680fc | **macOS** when the next frame is due | `main_thread.rs` `frame_due`, `work_due` |
| 7664b7ae0 | Press-goes-on test captures the pointer itself | `focus_memory.rs` tests |
| f35a303d8 | **Windows** a press survives the keyboard moving to a child (ASK-507) | `focus_memory.rs` `deactivate_keeping_pointer` |
| 607e13542 | **macOS** native views on whole device pixels | `native_host/macos.rs` |
| 797804b14 | **Windows** moving or sizing keeps up while the app animates | `window_chrome.rs` `input_waiting` |
| 23be473cd | **macOS** an accessibility query off-thread or re-entrant doesn't abort | accesskit `subclass.rs` `with_state`, on upstream's teardown |
| c03c867bd | An occluded present doesn't stop drawing | `presentation_retry.rs` |
| 6373d7947 | `aria_hidden` follows a state (docs) | `properties.md` |
| a9202bf39 | A tween of no time (docs) | `anime.md` |
| 1a342bc9b | A field's context menu in the app's language | `app_menu.rs` `localized` |
| 144427822 | Right-to-left interface | `system_colors.rs` `set_layout_direction` |
| 6c2190d1c | Menu localizer | `app_menu.rs` `localized`, `LOCALIZER_GENERATION`; caption labels remain for **Linux** only (Choices) |
| c5dae984c | Cancelled press ends in the script (docs) | `scripting.md`, joined with upstream's row |
| c5844730e | A window turns opaque or transparent in place | `window_chrome.rs` `set_opaque`, `win::` and `mac::` |
| 2309625de | **Windows** draws on the displays' GPU (docs) | `docs/windows.md` |
| 7a9fbdf3f | Popup renderers made again after a lost device | `popup_window.rs`, `popup_window/win32.rs` |
| 855230e8c | **Windows** a press whose release went elsewhere ends | `window_chrome.rs` `any_button_down` |
| 3266b3a48 | **Linux** X11 where Wayland is available | `native_host/x11.rs` |
| fc3d91822 | **Linux** native views under X11 | `native_host/x11.rs` |
| 0a53bf1ae | Composition events (docs) | `controls.md`, joined with upstream's row |
| 8a700b4ce | **macOS** input methods read the field in step with each key | winit macOS `view.rs`; test in `services.rs` |
| 331407a0b | **macOS** input methods read and edit the field | winit `view.rs` and `services.rs` through upstream's `SelectionServices`; our `TextInputServices` and `Ime::Replace` are gone (Choices) |
| 8ffb24cd8 | Whether a field is composing (docs) | `controls.md` |
| 5ba792b2d | **Windows** a press goes on when the keyboard moves (ASK-76) | `window_chrome.rs` `in_front`, `focus_memory.rs` |
| 3aa2fc5a5 | **Windows** the app turns while a window is moved (ASK-6, ASK-62) | `window_chrome.rs` move-loop timer, `in_size_move` |
| 2e943f664 | **Windows** snapshot with web pages (ASK-8, ASK-65) | `window_snapshot_windows.rs`, `platform.rs` |
| 09af60ddd | **Windows** a private window's menus stay out of captures | `popup_window/win32.rs` |
| 6c16ac006 | **Windows** saved frame across DPI and monitors | `window_place.rs`, `window_place/win32.rs` |
| 65a0b1d13 | Monitor counts only the attached tree | `examples/zgx_monitor/data.luau` |
| 3afdc2f56 | **Windows** an undrawn native view shows zgx's paint | `window_info.rs` `with_clip_children(false)`, `native_host/child.rs` `unclip_children`, `titlebar.luau` |
| 82af2f9f5 | **macOS** native blur fades at its sides | `native_host/macos.rs` |
| 4eb52a2d0 | **macOS** `backdrop_fade` over native views | `native_host/macos.rs`, `properties.md` |
| e12934a5b | **macOS** a scaled native view is drawn scaled | `native_host/macos.rs` `draw_scaled` |
| d77d8e4e2 | App keeps running on an unsettled layout (docs) | `ask-checkout.md` |
| e00e355d9 | **macOS** closing a window with a Touch Bar | **Upstream has it**: accesskit `subclass.rs` teardown (AccessKit #823) |
| ece05fd1c | **Windows** pass-through paint blends over a view | `native_host/child.rs` |
| ff345b1ce | **Windows** views inside their overlay box, hidden a frame late | `native_host/child.rs` |
| d97805fc9 | Bench reads its RSS from `getrusage` | `examples/workload_headless.rs` |
| 7dd99ba3f | Headless scenes drain the GPU every 240 frames | three `*_headless.rs` examples |
| 12e816152 | Microbenchmarks settle at a backlog | `examples/support/micro_harness.rs` |
| 0d7a24c55 | Underline colour (docs) | `text.md`, one row with upstream's |
| 300cbe941 | Dashed underlines, rounded link light (docs) | `text.md`, `rich-text.md` |
| 402d3d905 | Snapshot fits the image budget | `thumbnail.rs` |
| 20c9cf8ae | **macOS** window snapshot | `window_snapshot.rs`, `platform.rs`, `scripting.md` |
| dce2ec6fc | Attach menu stops at a parent loop | `examples/zgx_monitor/data.luau` |
| df223886f | **macOS** window buttons hidden or moved | `window_chrome.rs` `set_window_buttons`, on upstream's `place` with an offset per window |
| 59014897f | Process family measurements | `examples/zgx_monitor.rs` `mod usage` |
| a0992fe2a | **macOS** a drag drops on a page only where it shows | `native_drag.rs`, `native_host/macos.rs` `DragShield` |
| 13f0509ad | **macOS** a drag drops on a page in its own window | `native_drag.rs`, `native_host/macos.rs` |
| 50b62f09e | Selection radius (docs) | `controls.md` |
| 736008b81 | Trackpad phase (docs) | `scrolling.md` |
| 8075e943e | **macOS** blur keeps the corner while it blurs | `window_chrome.rs` `hold_corner` |
| 67b20d45f | Monitor finds its scripts in its bundle | **Upstream has it**; our `Resources/monitor/app.luau` path still looked in |
| a16e040f1 | Monitor attaches to a process tree | **Upstream has it** (cfbd2dd23) |
| a49daa13e | Files dragged over nodes (docs) | `drag-drop.md` |
| b67704f54 | **Windows** child views build and follow zoom | `native_host/child.rs` |
| 6d010d5e3 | **macOS** menus change in place | **Upstream has it** (f180737c7); our language check added |
| d897d3719 | `on_bounds`, drag gates (docs) | `scripting.md` |
| 210b37ae1 | App steps in undo history (docs) | `controls.md`, `events.md` |
| 61ddb7fb7 | **macOS** blur keeps to rounded corners | `window_chrome.rs` |
| 7ea394ea6 | **macOS** background blur radius | winit `set_blur_radius`; `window_chrome.rs` `set_background_blur` |
| e0147742e | Event on a removed node (docs) | `ask-checkout.md` |
| b5681acfc | **macOS** app items in the application, Window and Help menus | **Upstream has it** (55b4c058b, cfbd2dd23); `AppMenu::APPLICATION` stays as a name for upstream's `APPLICATION_MENU` |
| 0f14d0321 | A hidden presence lets the pointer through (docs) | **Upstream has it**: `dynamic.md` |
| 7819f1b46 | **macOS** opened documents arrive as file URLs | **Upstream has it** (cfbd2dd23): `native_events.rs` |
| 36a7196e6 | `on_aux_click` (docs) | **Upstream has it**: `events.md` |
| 7fda7748d | Describes ask/zgx (docs) | `ask-checkout.md` |
| 12cf55a1e | Rename to zgx | names throughout |
| c10245ed2 | **Windows** views on the device pixel grid | `native_host/child.rs` |
| 023c4a6b4 | **Windows** child windows as native views | `native_host/child.rs` |
| e8f4e2727 | Docs for the zeronsh base | `ask-checkout.md` |
| d279ea24c | `inert`, `keep_focus` (docs) | `design.md`, `scripting.md` |
| 012624174 | Public dependency (docs) | `ask-checkout.md` |
| c7057d7e4 | `ui.native` | `native_host/macos.rs`, `scripting.md` |
| 7f3caf90b | Navbar lab (docs) | `docs/styling.md` |

## 2. Choices

Something of Ask's is lost or changed:

- **VoiceOver check (macOS).** `accessibility.rs` is upstream's file. Our reading of whether VoiceOver is on, kept for a second, is gone: upstream reads it only when the accessible content changed.
- **Input methods (macOS).** Upstream's `SelectionServices` (`input_ranges`, `input_text`, `input_area`, `replace_input_range`, `select_input_range`) replaces our `TextInputServices`, `TextInputState`, `set_text_input_services` and `Ime::Replace`. A read-only field now answers an input method with its text; ours gave none.
- **Caption button labels (Windows).** Upstream's own caption buttons have no accessible labels, so the localized ones from 6c2190d1c remain only on Linux.
- **Full screen item.** `StandardItem::ToggleFullScreen` is labelled "Toggle Full Screen" and its action id is `standard:toggle-full-screen` (was `standard:enter-full-screen`). The macOS menu bar still says "Enter Full Screen" through the localizer. Ask uses the item by name in `src/shell/menu_bar.rs`; nothing in Ask names the old id.
- **Edge hit tests (Windows).** Ours in `window_chrome.rs` are replaced by upstream's in `windows_caption.rs`, with our corner cases added. Upstream's edge checks move from y 10 to y 20, because the corner now reaches 16 points. No tolerance changed.
- **`underline_offset`'s default** is documented as upstream's `auto`; ours was a tenth of the text size.

Changed from upstream to keep Ask's:

- Glass follows the window's active state (macOS, 6b7558d4e); upstream's is always active.
- Popups follow their owner's display affinity, and pooled ones shrink to 1x1 (Windows).
- An accessibility query that arrives off the main thread or re-entrantly falls back to the superclass (macOS).

Vendor versions: winit stays 0.30.13 and accesskit_macos 0.26.3; upstream moved neither. Both `ZGX_PATCH.md` files list the patches as they are now: winit items 17 to 28 are ours, accesskit_macos item 16.

`docs/ask-checkout.md` is untouched and still describes the 0.1.3 base.

## 3. Needs from others

**desktop-app**: every function its ledger asks of this area exists with the name given. Its line for 331407a0b says the app keeps `set_text_input_services` and `Ime::Replace` routing. Both are gone, and `application.rs` names neither, so only that ledger line is wrong.

**core-scene, core-widgets** (`crates/zgx`), all present on every branch pushed so far; keep them:

- `native_view.rs`: `NativePlacement::seen(&self) -> bool`, `BackdropPlacement.fade`, `native_at(&self, scene: &Scene, x: f32, y: f32) -> Option<NodeId>`, `native_zoom(&self, node: NodeId) -> f32`, `is_native(&self, node: NodeId) -> bool`.
- `input.rs`: `blur_keeping_pointer(&self, scene: &Rc<RefCell<Scene>>) -> DispatchResult`.
- `platform.rs`: `window_snapshot(&self) -> Pending<Option<crate::image::ImageData>>`.

**gpu-core** (`crates/zgx-gpu`): `is_on(&self, context: &GpuContext) -> bool`, `presents_filtered(&self) -> bool`, `clear_plane(&mut self)`, `readback()`.

**script-node, script-rest, core-widgets**: the docs describe both sides' properties. If an area drops one, its row goes too: `on_history`, `on_top_line`, `on_link_open`, `context_menu`, `underline = "dashed"` beside `underline_style`, `active`, `aria_hidden`, `aria_modal`, `backdrop_fade`, `filter`.

## 4. To test

macOS:

1. Japanese, Chinese and Korean typing in the address bar and the composer: marked text, picking a candidate, clicking away mid-word, the candidate window's place. Dictation and the emoji picker. The biggest change here. `ZGX_TRACE_IME=1` logs it; Ask's `scripts/ime-check*.py` read that.
2. Menu bar: application, Window and Help menus with no doubled item, Services filled, Enter and Exit Full Screen, titles after a language change, zgx's own Find and Zoom absent.
3. Traffic lights: at a zoom other than 100%, after a resize, a title change and leaving fullscreen; hidden with the sidebar. Dragging the window by its title area.
4. VoiceOver on: read the sidebar, open and close windows, close one on a Mac with a Touch Bar.
5. Popups and menus: place, closing on an outside click, on a second display, no hover under another app's window.
6. Ask Anywhere's panel: takes keys without bringing Ask forward, and Command keys work.
7. Blur behind the window: corners during a blur and a resize, opaque and back, inactive window.
8. Drop a file promised by Photos or Mail; drag from Ask onto a page and out of the window.
9. File dialogs; copy and paste of text, images and files.

Windows:

1. Resize from every edge and corner of a frameless window, above all beside the close button. Snap layouts on the maximize button.
2. Drag and size a window while a page animates; maximize and restore.
3. Popups: a private window's menus absent from a screen capture; menus after a driver reset (Win+Ctrl+Shift+B).
4. A new page shows zgx's paint, not the desktop, before it draws. Transparency effects on and off.
5. Touchpad scroll, pinch, touch; a press on a tab while a page holds the keyboard.
6. Reopen at the saved size on a second monitor with another scale.

Linux (X11): typing goes to the right place wherever the pointer is, page to address bar and back; copy in a page and paste in Ask; a window snapshot; input methods.

## 5. Unsure

- Nothing was compiled. The likeliest breaks are the hand-joined Windows and Linux blocks, which this Mac could not have checked anyway: `window_chrome.rs` `win::set_opaque`, `popup_window/win32.rs`, winit x11 `event_processor.rs` (`keyboard_owner`).
- `vendor/winit/src/platform_impl/macos/view.rs`: our key ordering (`ime_took_key`, `beyond_marked`) on upstream's `SelectionServices`. `firstRectForCharacterRange` (line 538) leaves `actualRange` unwritten when the field has no area.
- `window_chrome.rs` `set_window_buttons`: offsets sit on upstream's `place`. Ask moves the buttons itself in `src/shell/glass.rs`, so two movers may disagree.
- `window_info.rs`: upstream's `raster_first` with our `with_clip_children(false)` on Windows, untested together.
- The merge of `native_host/macos.rs` had no conflicts and reads whole: our drag shield and backdrop ramps with upstream's key monitors and glass panes. Unproven.
- `rustfmt` would still reformat lines in `native_host/macos.rs`, `native_host/x11.rs`, `thumbnail.rs`, `window_place/win32.rs`, `window_snapshot_linux.rs` and `window_snapshot_windows.rs`. Left alone.
