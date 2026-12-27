# gpu-rest

Files: `crates/zgx-gpu` except what gpu-core has, `vendor/cosmic-text`, `vendor/wgpu-hal`.

State: no conflict markers in these files, and every Rust file changed parses under `rustfmt --edition 2024`. gpu-core and core-scene are merged in, and `port/integration` (a7573d74f) merges with this branch without a conflict. **Nothing was compiled, no shader was validated and no test was run.** Not finished: the Direct3D 11 blur shaders (see "Needs from others").

## 1. Kept

**kept**: our behaviour is in the merged code. **partly**: upstream has some of it, the rest is ours. **upstream**: upstream does it, ours is gone. **dropped**: neither has it.
Rows are about these files only; gpu-core's ledger has the same commits' `lib.rs` halves. Places are in `crates/zgx-gpu/src` unless a path is given; `ct/` is `vendor/cosmic-text/src`, `hal/` is `vendor/wgpu-hal/src`.

| Commit | What it does here | State | Where it lives now |
|---|---|---|---|
| 7f3caf90b | Closed-form shadows; compile options as wgpu's | partly | shadows are upstream's (draw.wgsl); the options are in `metal_frame.rs` `Library::translated`, `msl_version` |
| 12cf55a1e | Rename to zgx | upstream | draw.wgsl |
| 96e0e25b5 | Shadows on direct Metal match WGSL | upstream | draw.metal is translated from draw.wgsl; `translated_shaders_match` |
| 023c4a6b4 | Child windows as native views | kept | `composition.rs` |
| d57dd22a9 | Border clips at the padding box | kept | test in `tests/rounded_clip.rs` |
| a609b20d3 | A frame over the texture budget is skipped | kept | `native_surface.rs`; tests in `pixels.rs` |
| 64e4d9285 | Colour emoji | upstream | upstream's own emoji shaping and Core Text pictures; `ct/emoji.rs` is gone; our `tests/emoji.rs` stays |
| 353e55f4d | Content moving inside a scroll repaints where the copy carries it | upstream | the copy planner; our test stays |
| 4589b4e97 | Recover from DXGI device removal | kept | `dxgi_present.rs` `Owner::failure` |
| 20c9cf8ae | Shader fills that sample an image | kept | `decoration.rs`; `tests/shader_fill.rs` |
| 402d3d905 | A window's snapshot fits the image budget | kept | `examples/swipe_bench.rs`; test in `pixels.rs` |
| ef281f3ab | A layer longer than a texture draws coarser | upstream | our test stays |
| 7a6db430a, 41e16b58a | Fallback families found through an index (one patch, twice) | kept | `ct/font/system.rs` `family_index` |
| 6521a0578 | Images draw through a mip chain | upstream | `upload.rs` levels |
| 9e9578b02 | Recover from a driver timeout | kept | `dxgi_present.rs`; the shader halves are upstream's |
| cbff42f0f | Uploads target level 0 only | kept | `upload.rs`, the level-0 view |
| b28b3f5b1 | Presents name what a replaced present changed; the system's GPUs | kept | `dxgi_present.rs` `unseen_rects`; `system.rs` |
| 6a22815ab | A swap chain that refuses to resize is made again | kept | `dxgi_present.rs` `resized` |
| 9afc8aced | A layer over the budget doesn't break later frames | upstream | `effects.rs` |
| 6d3d495d8 | A failed frame leaves no effect jobs | kept | `effects.rs`; test in `pixels.rs` |
| 687d64ccd | Tests of the two above | partly | one kept, one dropped (Choices) |
| 8ed649674 | A layer too large draws coarser or not at all | kept | tests in `pixels.rs` |
| 7a9fbdf3f | Overlay renderers come back after a lost device | kept | test in `tests/device_loss.rs` |
| 0262c831c | A window's target stays within the largest texture | kept | test in `tests/media_limits.rs` |
| f626485d3 | GPU reports name adapter and losses | kept | `diagnostics.rs`; `surface.rs` counters |
| 44b0758a9 | Diagnostics write nothing to stderr | kept | `diagnostics.rs` |
| a065b976e | Content that won't draw doesn't end the app | partly | test in `tests/canvas.rs`, renamed (Choices) |
| e02e552a2 | An effect pass binds its layer once | upstream | `effects.rs` |
| 195e799cb | Shaders compile ahead | partly | upstream's `warm.rs`; one compile per source in `hal/metal/device.rs` `shared_library` |
| b3c56164b | One prioritized pool; libraries shared per source | partly | sharing kept as above; the pool's order is upstream's |
| 7a045a826 | First launch: the shifted copy compiles ahead | kept | `warm.rs` |
| c0f5c2035 | Shipped Metal libraries; compiles can be held | kept | `hal/metal/device.rs` `shipped`; `warm.rs` `hold`, `gated` |
| 5b608739a | Crisp text and icons at 100 to 150% off macOS | partly | icons in `svg.rs`; light hinting on Windows only, `ct/swash.rs` `light_hinted`; Linux is upstream's `vendor/swash` |
| 9d67d04fa | Layers over the budget together draw coarser | upstream | our test stays |
| 2309625de | Windows draws on the GPU its displays hang off | kept | `system.rs`; the rule in `tests/adapter.rs` |
| 3006034f4 | Layers over the budget stay sharp | kept | test in `pixels.rs` |
| 874c98fed | macOS: one installed Han face, nearest weight | partly | `ct/font/fallback/mod.rs` `weight_rank`; the list is upstream's (Choices) |
| fe0f8b91f | Han text follows the interface language | kept | `ct/font/system.rs` `set_locale_override`, `sync_locale`; `ct/font/fallback/mod.rs` `han_region` |
| 981d7a0ea | Missing letters come from the face's own fallbacks (Vietnamese) | kept | `ct/font/fallback/mod.rs`; `ct/shape.rs` `decomposed_clusters` |
| 144427822 | Arabic, Hebrew, Urdu, Thai, Indic take the system's faces | kept | `ct/font/fallback/{macos,windows}.rs` |
| c03c867bd | An occluded present doesn't stop a window for good | kept | `dxgi_present.rs` `occluded`; `diagnostics.rs` |
| f3df5c882 | A chain never shown falls back to wgpu's | kept | `dxgi_present.rs` `never_shown` |
| d9f44a56e | One CJK face per line, at the text's weight | kept | `ct/shape.rs` `line_cjk`; `ct/font/fallback/mod.rs` `set_cjk`, `next_cjk`; the key in `ct/shape_run_cache.rs` |
| a4a8eb0a5 | Cheaper blur, SVG tint, sampler reuse | partly | `svg.rs`, `metal_frame.rs`; the effect passes are upstream's |
| d985cc0cc | Windows share their Metal pipelines | kept | `metal_frame.rs` `Shared`, `shared` |
| 8d43f4e11, 087d10566 | A wider scroll copy, and its revert | dropped | they cancel out; see "To test" 1 |
| 396c201f3 | Cached mask bindings are pruned | upstream | `effects.rs`, `atlas.masks.retain` |
| 4cadfb995 | An image too large draws downscaled | upstream | tests in `pixels.rs` restated |
| 64db9adc2 | A mask too large is left out | upstream | upstream draws masks at their drawn size, so none is too large |
| f99b643da | `ZGX_GPU_SOFTWARE=1` draws on WARP | kept | `hal/dx12/instance.rs` `expose_software_adapter` |
| 7f5524bfe | 120 Hz pacing, retained rendering | kept | `planes.rs` |
| 5c6219b87 | No present stalls | partly | `layer_present.rs` `gpu_busy`, `wait_gpu`; upload slots are upstream's `take_remap`; regions in the ring dropped |
| 6b7558d4e | Idle GPU and video memory | kept | `layer_present.rs` |
| a369ed628 | No retained buffers under the Game Filter | kept | `dxgi_present.rs` `filtered`; `tests/present_filter.rs` |
| a9ee1c396 | One-sided backdrop blurs | kept | `blur.wgsl` `sigma`, `blurred`; `examples/blur_bench.rs`; `tests/progressive_blur.rs` |
| 88d2ebc75, 8a070da87 | Tight strips; no work in a blur's empty middle | kept | `metal_frame.rs` `Frame::blur`'s `slots` |
| f87e8d89c | Factor-1 blurs read the target directly | dropped | speed only |
| 321e7cbe6 | Blur skips fetches it doesn't need | kept | `blur.wgsl` |
| af05bba76, 644ae7db1 | Tight blur damage; mid-ramp fidelity | kept | `tests/progressive_blur.rs` |
| 9b86e9435 | Windows goes back to the GPU | kept | `system.rs` |

64 commits: 40 kept, 9 partly, 12 upstream's, 3 dropped. 12 merges besides.

## 2. Choices

Something of Ask's is lost or changed:

- **Some symbols lose their colour.** ✅ and ⭐ with no variation selector stay in the text's colour where the text's face, or the system's, has them, as in Chrome. Ours always drew them in colour.
- **Chinese on macOS** falls back to upstream's list (PingFang SC, Heiti SC). Hiragino Sans GB is no longer on it.
- **Two speed paths are gone**: factor-1 blurs reading the target directly (f87e8d89c) and regions in the vertex ring (5c6219b87).
- **The guard for a mask too large for a texture** (64db9adc2) is gone, as upstream never makes one.

Tests changed:

- `tests/text_scripts.rs`, `an_app_language_decides_which_font_its_han_characters_take`: under zh-CN it now asks only that kanji is not in the Japanese face. Upstream expects the line's kana in another face; ours draws the whole line from the Chinese one (d9f44a56e, a bug a person reported).
- `tests/canvas.rs`: ours is now `a_canvas_past_the_raster_budget_leaves_what_is_over_it`, without `image_uploads == 0`: upstream draws the part within the budget.
- `tests/pixels.rs`, images: `images_over_the_byte_budget_drop_only_the_image` is now `images_past_the_byte_budget_together_draw_at_the_size_they_show`. `images_dropped` and `images_fitted` are gone; the tests that read them check `take_issues()`.
- `tests/pixels.rs`, layers: `layer_over_the_texture_budget_renders_coarser_or_fails_and_recovers` is dropped. `layers_over_the_budget_together_still_draw` and `layer_texture_budget_rasterizes_coarser_and_recovers_after_removal` cover it.
- `tests/pixels.rs`, blurs: pass counts are 3 again, since the direct path is gone.
- `tests/emoji.rs`, `tests/cjk_fallback.rs` and `tests/progressive_blur.rs` were in no test group, so they would never have run. They are listed now (`tests/text/main.rs`, `tests/rendering/main.rs`). I found no other unlisted test file in the repo.
- `tests/adapter.rs`: upstream's child run asked for a test by a name that matches none, and so passed without testing. Fixed.

Something of upstream's is not used:

- Blur atlases on direct Metal start cleared, not undefined: a slot can now be drawn as strips, and a sample at a strip's edge must read what the wgpu path reads.
- cosmic-text looks at the family's own fallbacks and the line's CJK face before upstream's order. On macOS the platform's choice still comes before the CJK face.

## 3. Needs from others

- **gpu-core**, `crates/zgx-text/src/text.rs`, `drawn()`: on Windows, before `crate::direct_write_glyphs::glyph_image(fonts, key)`, call `swash.light_hinted(fonts, key)` (`SwashCache::light_hinted`, `vendor/cosmic-text/src/swash.rs:753`) and return its image if there is one. Without it nothing calls it, and Geist at 100 to 150% may again have its horizontal strokes smeared over two grey rows (ASK-2). Compare the two on a Windows screen first: DirectWrite may be good enough.
- **Whoever has Windows with FXC**: make `blur.hlsl` and `dxbc/blur_*.dxbc` again. They are upstream's and don't know our one-sided blurs, so `translated_hlsl_matches` fails and Direct3D 11 draws backdrop blurs wrong. `.github/workflows/d3d11-dxbc.yml` does it, or `ZGX_BLESS=1 cargo test -p zgx-gpu --features d3d11 --lib translated_hlsl`. Direct3D 11 is off unless built with `d3d11` and run with `ZGX_D3D11=1`; Ask does neither.
- **core-scene**: nothing. Every name gpu-core listed exists on b538d80eb with the signature used, `FillShader::layer` included. `is_dashed` is gone from the integration branch, and so is its one use.
- **gpu-core**: every name it asked of this area exists. `warm::gated` is at `warm.rs:246`.

Checked by hand, since no compiler does: each shader struct against the Rust that fills it, in WGSL and in Metal. All match, and all are made of 16-byte rows, so no padding can differ.

| Struct | Size | Written by |
|---|---|---|
| quad instance (draw, polyline) | 128 B, 8 vec4, locations 0 to 7 | `Quad` in `lib.rs` |
| region | 160 B, 10 vec4 | `Region` in `lib.rs` |
| `Blur` | 160 B, 10 vec4 | `BlurRecord` in `lib.rs` |
| blur `Slot` | 48 B, 3 vec4 | `SlotRecord` in `lib.rs` |
| effects `Job` | the first 7 lanes of a quad | `effects.rs` |
| shifted copy | 32 B, 2 vec4 | `lib.rs` |

## 4. To test

1. **Scrolling the sidebar's tab list: rows or bars smeared along the scroll.** The scene of the revert 087d10566, from the run that led to it:
   - Ask's UI bench at 1440 by 900 points, scale 2: `BENCH_WINDOW=1 BENCH_VERIFY=1 python3 scripts/perf/slot.py target/debug/ask-ui-bench --ui ui --scenarios scripts/perf/scenarios/load.json --only "sidebar 100 tabs: scroll"`. By hand: History page, tabs in the sidebar, 100 tabs; wheel down 60 points twenty times, a frame each, then up 60 points ten times.
   - The view is the tab list, 236 by 464 points at (27, 337), under a fade at its edges. The first step down already differed: 8910 pixels, by 133 of 255 at most. Every line must say `verify: 0 pixels differ`.
   - The second scene is `--only "200-turn side chat: scroll"` in the same file: the composer over the chat's foot was copied up the transcript, one 90-point step each frame.
   - Then all of `load`, `agent`, `sidebar` and `newtab-scroll`.
   - Causes found then: (a) what lay in the strip a scroll exposes counted as repainted anyway, but was not repainted where the copy put it (the composer); (b) in the sidebar, icons were sampled differently by direct Metal and wgpu, so copied icons differed from ones drawn again. Upstream's planner repaints both places whatever the damage (`copy_blocker_of`, `carried.extend(carry(ink))`), and both paths now sample the nearest mip. By reading, neither cause is left; the bench has not been run.
2. Chinese, Japanese and Korean text in each interface language: one face and one weight along a line. Try "哔哩哔哩 ( ゜- ゜)つロ 干杯~-bilibili" as a title.
3. Vietnamese in Geist: accents stacked on each other, or letters from another face.
4. Glass and one-sided blurs: a hard edge where the blur should fade out, blur on the wrong side, a seam in the middle of a blur on several sides.
5. macOS: frames missing or old after hiding, resizing, or opening a second window; a second window's shaders and blurs right from its first frame.
6. **Windows**: reset the driver (Win+Ctrl+Shift+B); minimize and return; let the display sleep; turn on the NVIDIA Game Filter. The window must go on drawing, with no stale rectangles.
7. **Windows**, fast scrolling in Settings: rows left behind.
8. **Windows** at 100, 125 and 150%: smeared horizontal strokes in text, soft icons.
9. Emoji in a line, alone, and with skin tones; ✅ and ⭐.
10. Icons and SVGs: tint, sharpness, and no shimmer as they shrink.
11. A drawing larger than the canvas budget, a very large picture, a very long page in one layer.
12. First launch from a built app: the shipped Metal libraries are used, and nothing compiles while Chromium starts.

## 5. Unsure

- `tests/pixels.rs`, `tests/canvas.rs`: the restated image and canvas expectations come from reading upstream's cache, not from a run.
- `tests/emoji.rs`, `tests/cjk_fallback.rs`: written for our shaping, never run against upstream's. A failure may be the test's. **Both pass on macOS.**
- `vendor/cosmic-text/src/font/fallback/mod.rs`: on macOS Core Text chooses per character before the line's CJK face does, so a Chinese title with kana in it may still mix two faces. **Answered: it could; one face is chosen for the line now (compile.md, section 1).**
- `vendor/cosmic-text/src/font/fallback/windows.rs`: upstream's tests of Chrome's per-script faces may expect another face than our one per line.
- `vendor/cosmic-text/src/font/system.rs:735`, `sync_locale`: runs when a fallback is looked for, so text in ASCII alone doesn't. Harmless as far as I can see.
- `vendor/cosmic-text/check/src/main.rs`: it compares with stock cosmic-text, and will list our intended differences for Han text.
- `crates/zgx-gpu/tests/metal_libraries_built.rs`: counts three libraries for each renderer. Our sharing between windows is per device, so this holds only if each `GpuRenderer::new` has its own device.
- `metal_frame.rs`, `msl_version`: sources compiled at start use the system's newest Metal version, the libraries built ahead use 2.4. That test also compares the two byte for byte.
