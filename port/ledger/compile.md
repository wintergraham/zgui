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

## 2. Behaviour changed

Against upstream, on Windows: a font with no hinting of its own is light-hinted by swash, not drawn by DirectWrite. That is what ours did. Chrome's contrast still applies to it. A glyph drawn transformed isn't hinted, as before.

Against both parents, everywhere: a required module's top level belongs to its script, whatever required it first (section 1). No upstream test or document says otherwise: `state.md`'s "what owns what" didn't mention modules and now does. `ui.use_state` and `ui.use_context` at a module's top level are now always errors; they worked when a component happened to require the module first. A module's `ui.on_mount` still runs as the component requiring it mounts.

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
- New in zgx-script `tests/ownership.rs`: `a_module_first_required_in_an_effect_keeps_its_timers_as_the_effect_reruns` and `a_module_first_required_in_a_component_outlives_it`. Not run yet.

- zgx-gpu `tests/direct_write_glyphs.rs` (Windows only): `texts_glyphs_are_direct_writes` expected DirectWrite's glyphs of Geist, which is a font with no hinting of its own. It checks DejaVu Sans, which has instructions, and the new `an_unhinted_fonts_glyphs_are_light_hinted` checks Geist against `light_hinted`. The quarter pixel check stays on DirectWrite's Geist. **Not run: it needs Windows.**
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
