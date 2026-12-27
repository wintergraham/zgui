# gpu-core

Files: `crates/zgx-gpu/src/lib.rs`, `crates/zgx-gpu/Cargo.toml`, the removed `crates/zgx-gpu/src/{text,prepared,font_cache}.rs`, and `crates/zgx-text` (where upstream moved those three).

State: no conflict markers in these files, all pass `rustfmt --check`, both sides' tests are here but one (see Choices, "Scroll copies"). Nothing was compiled and no test was run. `lib.rs` also calls into files gpu-rest still has to resolve, so it can't build before that area is in.

## 1. Kept

**kept**: our behaviour is in the merged code. **partly**: upstream has some of it, the rest is ours. **upstream**: upstream does it, ours is gone. **dropped**: neither has it.
Places are in `lib.rs` unless another file is named.

| Commit | What it does | State | Where it lives now |
|---|---|---|---|
| 7f3caf90b | CSS box shadows: exact, only outside the box | upstream | the shadow quads and `decoration::shadow_corners`; draw.wgsl takes upstream's meaning of the fields |
| c10245ed2 | Native views and cached layers on the device pixel grid | upstream | layer placement in `render_flat_taking` |
| b615fe586 | Flat fills under rounded clips drawn by the cheap shader away from the corners; frames counted | upstream | upstream's own flat bands (8d6af1a77); `unrounded` is gone |
| a609b20d3 | A frame over the texture budget is skipped, the app stays | kept | `GpuError::is_over_texture_budget` |
| 64e4d9285 | Emoji keep their own colours | partly | `Shaped::colored`; the picture is Core Text's, `zgx-text/src/text.rs` `emoji_image` |
| 4cdb8bdd1 | Scroll copy repaints a rounded card's corners | upstream | `Scene::scroll_corners` |
| 1d5c8f429 | Cache cleanup walks the scene once | upstream | `images_showing` |
| 20c9cf8ae | Shader fills that sample an image | kept | the `Background::ShadedImage` arms |
| 375a3e5c2 | An empty line takes no room; a broken text cache starts again | partly | root bug fixed upstream (31f1432d9); `TextCache::recover` in `zgx-text/src/prepared.rs` |
| 402d3d905 | A window's snapshot fits the image budget | partly | upstream's `image_budget`; `NATIVE_SURFACES` (160 MiB) for native surfaces |
| ef281f3ab | A layer longer than a texture draws coarser | upstream | the layer sizing by `max_texture_dimension` |
| 300cbe941 | Dashed underlines | partly | `RichDecoration::line_style` in `zgx-text/src/text.rs`; upstream draws the dashes |
| 61ef57cd2, 4da637873 | A dropped text buffer's lines are used again (one patch, twice) | kept | `spare_lines`, `recycle_lines` in `zgx-text/src/text.rs`; `shape_text` |
| 6996a6c4c | The GPU wait overlaps the pacing (macOS) | kept | `sync_tile` |
| 30c11bb63 | Frames answering input show at once | kept | `sync_tile`, `begin_layer_frame` |
| 6521a0578 | Images draw through a mip chain | upstream | `mip_image`, images at drawn size |
| 422f11c84 | Glyph clusters clamp to the text | kept | `clamped_range` in `zgx-text/src/text.rs` |
| 9e9578b02 | Windows recovers from a GPU driver timeout | kept | the device-lost callback, `GpuError::is_device_lost` |
| 27ee8a517 | Windows text has DirectWrite's weight and contrast (ASK-2, ASK-89) | upstream | DirectWrite glyphs and `glyph_coverage`; our curve stays for icons, `mask_curve` |
| 45dbd76a1 | Shader fills compile off the frame | partly | `SharedShaders` over upstream's `compile.rs` |
| b28b3f5b1 | Windows presents name what changed; copies only from a buffer holding the last frame; the system's GPUs | kept | `holds_last_shown`; `system::adapters` |
| 6a22815ab | A swap chain that refuses to resize is made again | kept | the resize path's `remade` |
| 8e1f8246a | Scroll copies repaint what a still rounded clip cuts (ASK-184) | kept | `past_round` |
| 9afc8aced | A layer over the budget doesn't break later frames | upstream | layer sizing in `render_flat_taking` |
| 87b8f3a53 | The layer budget grows with the window | upstream | the layer budget |
| a8689cd77 | A truncated text's lines and carets stay in the text | kept | `ShapedText::slice`, `line_carets`, `carets_x` in `zgx-text/src/text.rs` |
| 6d3d495d8 | A failed frame leaves no effect jobs | kept | `stale` at the start of a render |
| 8ed649674 | A layer too large draws coarser or not at all | partly | upstream's sizing with the ASK-400 floor |
| 7a9fbdf3f | Overlay and popup renderers come back after a lost device | kept | `for_overlay_layer`, `for_overlay_visual`, `for_window_visual` |
| 0262c831c | A window's target stays within the largest texture | kept | `max_texture_dimension` where targets are sized |
| f626485d3 | GPU reports name adapter, presentation, losses | kept | the `diagnostics::` calls |
| a065b976e | Content that won't draw doesn't end the app | kept | `canvas_texture`, `canvas_tiles` (`Ok(None)`, `Ok(false)`) |
| 195e799cb, b3c56164b | Fast launch: shaders compile ahead in one prioritized pool | partly | upstream's `Warming`; layer shaders and per-source sharing in `SharedShaders`. The priority queue is dropped |
| 7a045a826 | The first submission is waited for last; the shifted copy compiles ahead | partly | the wait before "GPU device idle"; the shifted copy compiles when first drawn |
| c0f5c2035 | Shipped Metal libraries; compiles held while Chromium starts; unseen frames don't wait | kept | `hold_compiles_ahead`, `first_frame_unseen`, `frames_seen`; vendor wgpu-hal `metal/device.rs` `shipped` |
| 5b608739a | Crisp text and icons at 100 to 150% off macOS | partly | text is upstream's (DirectWrite, autohint); icons `snapped_raster` |
| 9d67d04fa | Layers over the budget together draw coarser | partly | as 8ed649674 |
| 2309625de | Windows draws on the GPU its displays hang off | kept | `power_preference`, `preferred_dx12_adapter` |
| 3006034f4 | Layers over the budget stay sharp (ASK-400) | kept | `floor` in the layer sizing |
| fe0f8b91f | Han text follows the interface language | kept | `set_text_locale` in `zgx-text/src/font_cache.rs`; needs vendor cosmic-text |
| 981d7a0ea | Missing letters come from the face's own fallbacks (Vietnamese in Geist) | kept | `set_family_fallbacks`, same file; needs vendor cosmic-text |
| c03c867bd | An occluded present doesn't stop a window for good | kept | `presentation_occluded`, `diagnostics::presented` |
| f3df5c882 | A swap chain the compositor never shows falls back to wgpu's | kept | `presents_never_shown`, `stop_own_swap_chains` |
| 7a27fffd0 | A truncated line a float step too wide shows whole | kept | `cut` in `zgx-text/src/text.rs` |
| 8ab60a6c0 | A device lost during a frame fails as lost, no panic | kept | the lost checks around encoding |
| a4a8eb0a5 | Blur, damage culling, SVG tint, sampler reuse, Windows pacing | partly | `blur_damage` and the tint ours; the reach walk upstream's `backdrop_filters` |
| f5d4fa002 | Layer shaders compiled ahead are the ones drawn with | kept | `SharedShaders` |
| 8d43f4e11, 087d10566 | A wider scroll copy, and its revert | dropped | they cancel out; the test hook stays |
| 396c201f3 | Shape cache scales; scene and GPU leaks pruned | partly | `make_shape_room`; upstream prunes the rest |
| 420d044a9 | The present log says when a frame waited for the GPU | kept | `present_log::log` in `finish_direct` and `sync_tile` |
| 66b664fe8 | A frame's notes say why it went through wgpu | kept | "drawn through wgpu, not straight to Metal" |
| d75bf896d, 1ed473ee1, bc2608034, 279652eac | Which nodes over a scroll view stop its copy | upstream | 6bc007cb8, `uniform_across` and the copy planner |
| f1bdac5c0 | Shipped shaders checked off the script thread | kept | `check_shaders_in_background`, `queue_check` |
| 48cdff2ce | Linux: no swap chain, so the processor draws | kept | `GpuError::is_unpresentable` |
| 4cadfb995, cfd3c7c1b, 64db9adc2 | Images too large draw smaller, or are left out | upstream | upstream's image cache (a warning and `Ok(false)`) |
| 9edf1324a | Injected failures count down | kept | `inject::fail_frames` |
| f99b643da | `ZGX_GPU_SOFTWARE=1` draws on WARP | kept | `software_asked` |
| 3b9b27b99 | Copy the pixel-aligned part of fractional scrolls | upstream | the copy planner |
| f811b680a | Windows shader cache written off the frame | partly | `keep_compiled_shaders`; the blur pipelines' thread on Direct3D 12 |
| 7f5524bfe | 120 Hz pacing, retained rendering | kept | `sync_tile`, `metal_submitted`, `Kept::fade_revision`, `Kept::plane` |
| 5c6219b87 | No present stalls | partly | `poll_direct_completed`, `recycle_atlas`; clip-table packing and the text cache's per-chunk keys dropped |
| 6b7558d4e | Idle GPU, video memory, teardown | partly | `trim_hidden`, `made_shaders::wake`, the alpha mode switch; image eviction is upstream's |
| a369ed628 | No retained buffers under NVIDIA's Game Filter | kept | `presents_filtered`; Cargo.toml `present_filter` |
| 2f94c4a41, a9ee1c396, 88d2ebc75, 8a070da87, 321e7cbe6, af05bba76, 644ae7db1 | Directional backdrop blur and its tight damage | kept | the blur planner (`slots`, `resolve_range`, `sample_bounds`); needs `blur.wgsl` |
| f87e8d89c | Factor-1 blurs read the target directly | dropped | speed only; upstream's planner has no such slot |
| 9d18d91e0 | A window keeps retrying after a renderer panic (ASK-821) | kept | the device-lost callback is set before the first submission |
| 9b86e9435 | Windows goes back to the GPU | kept | `GpuContext::could_use_gpu` |

Merges: 9c502894c, 8eca034bc, 107326f87, 62c69dd78, c86a66eba, ae836c4e3, 928a9c8a7, a7e8d490c, c45844b75, 99bc28e4d, 37d68c66b. What they joined is in the rows above; their resolutions were read as part of our tip, not one by one.

81 commits: 44 kept, 16 partly, 18 upstream's, 3 dropped. 11 merges besides.

## 2. Choices

Something of Ask's is lost or changed:

- **Images** are wholly upstream's: cached at drawn size, one shared budget, a warning when one is left out. Our mip and downscale paths are gone.
- **Broken text cache.** Upstream fixed the cause. If the cache is ever inconsistent again, one frame is lost to a contained panic and the next starts clean. Ours lost no frame.
- **Scroll copies** follow upstream's rules, plus `past_round` (ASK-184) and `holds_last_shown`. Upstream copies in more cases than our revert 087d10566 allowed. That revert was for wrong pixels, so test it. One of our tests, `a_node_over_a_scroll_view_is_named_as_what_keeps_it_from_copying`, is gone: upstream replaced it in 6bc007cb8 with `a_node_over_a_scroll_view_repaints_itself_and_the_view_copies`, which expects the opposite.
- **Shaders not compiled yet**: upstream draws the content without the shader until it is ready.
- **Launch compile order.** Our priority queue is dropped. The shaders still compile ahead, in upstream's order, and the shifted copy compiles when first needed.
- **Speed only, dropped**: factor-1 direct blurs (f87e8d89c), clip-table packing and per-chunk text keys (5c6219b87), the `fill_validates` cache.
- **Dashed underlines** have upstream's (Chrome's) dash lengths, not our 3 and 2 thicknesses. The processor draws them solid.
- **Windows text gamma** is upstream's DirectWrite path, not our curve.
- **`ZGX_GPU_SOFTWARE=1`**: `software_only()` also answers true, so an opaque window on `Auto` draws on the processor raster rather than WARP.

Something of upstream's is not used:

- **macOS tiles** are handed over once scheduled (`sync_tile`), not once completed.
- **Busy surface**: a new one is made rather than sleeping until it is free.
- **Layer sizes** keep our ASK-400 floor: a window-sized layer never draws coarser than the display, even over the budget.
- **Direct3D 12** uses the vertex ring on NVIDIA only and no mapped uploads, as ours did.
- **Native surfaces** may use the larger of upstream's image budget and 160 MiB.

## 3. Needs from others

**gpu-rest, `vendor/cosmic-text`** (decides Vietnamese, Japanese and Chinese text)

- Keep `FontSystem::{set_locale_override, set_family_fallbacks, family_fallbacks, sync_locale}`. `sync_locale` runs when a fallback iterator is made, and upstream's `set_language` must agree with it.
- `FontFallbackIter::next`: the family's own fallbacks first, then upstream's `next_platform()`, then the lists. `next_platform` must see the synced locale, or Han text stops following the app's language.
- Keep both sides' tests.

**gpu-rest, `crates/zgx-gpu`**

- `metal_frame.rs`: upstream's API (`begin(target, vertices, viewport, regions: &[u8], points, effects, first)`, `commit_presenting`, `switch`, `nearest`, `mixes`, `start_fill(shader, wait)`), except `Frame::blur(frame, target, atlases, halves, records, slots: &[(u32, Scissor)])`: `for &(index, rect) in slots { self.scissor(rect); self.triangle(index) }`. `validated_module`, not `fill_validates`. Sources still go through `wgpu::hal::metal::shared_library`, or the shipped libraries aren't used.
- `blur.wgsl`: `struct Blur { bounds, effect, area, shape, ramp, slots, round0, radii0, round1, radii1 }`. Our `sigma()` (`slots.w` 0: widths for top, right, bottom, left; 1: `clamp(dot(p, ramp.xy) + ramp.z, 0, 1)`) and `blurred()` (`effect.y` the top level's sigma, `effect.w <= 0` uniform), with upstream's `fs_reduce`, `fs_reduce4`, `mirrored`, `kept`.
- `warm.rs`: upstream's `Warming`, `Warm`, `Quads`, plus our `Hold`, `pub fn hold() -> Hold` and a new `pub(crate) fn gated<T>(f: impl FnOnce() -> T) -> T`, used by `Warming::start`'s threads and `compile::spawn`'s worker. `gated` doesn't exist yet and `lib.rs` calls it. Our `Kept`, `Owner`, `Priority` go. Optional: compile `crate::copy_offset_pipeline` ahead.
- `layer_present.rs`: `Buffer.inflight: RefCell<Option<CommandBuffer>>`, `gpu_busy()`, `wait_gpu()`, and `Buffer::from_drawable` setting `inflight`.
- `upload.rs`: upstream's, without `poll_metal`, `submitted_metal` and `Slot::inflight`.
- `svg.rs`: `SvgCache::get_mask(node, source, width, height, scale)`, calling `crate::mask_curve()`.
- `planes.rs`: `divided()`, `filter_inherited()`, `plane_world`, `plane_offset()`; `PlaneState: Clone + PartialEq`.
- `draw.wgsl`, `draw.metal`: upstream's meaning of the shadow fields.
- `dxgi_present.rs`: `filtered`, `removed`, and the chain's `remade`, `resized`, `occluded`, `never_shown`, `current`.
- `surface.rs`: `ConfigureFailure` stays `pub(crate)`.
- vendor `wgpu-hal`: `expose_software_adapter()` and `expose_preferred_adapter(power)` (`dx12/instance.rs` still conflicts).
- Unchanged names used here: `diagnostics::{device_lost, scaled, presenting, opened, failed, presented}`, `system::{chose, presenting, on_processor, lists_gpu, low_power_gpu_drives_no_display}`.
- `tests/pixels.rs`: the assertions on `images_dropped` and `images_fitted` (near 606, 1006, 1085 to 1153) and `image_count_budget_drops_one_image_and_recovers_after_removal` describe our old image cache. They need restating against upstream's.

**core-scene**: `BlurFade`, `BlurSide`, `sample_bounds`, `active_bounds`, `resolve_range`, `blur_fade(id)`, `popup_has_backdrop_blur`, `fade_revision`, `snap_kept_item`, `Background::ShadedImage { image, .. }`, `SvgData::tint`, `Scene::{scroll_corners, layer_items_around, layer_ink}`, `decoration::made_shaders::{wait_after, wake}`, `FillShader::layer`, `Decoration::is_dashed()`.

**desktop-app**: `could_use_gpu` reads the environment (`software_asked`), as asked, not upstream's cached `software_only()`. The other names its ledger lists are all here. On a language change the app should also call `GpuContext::set_text_language`, which clears the text cache.

## 4. To test

1. Scrolling the sidebar, a chat and a page list, with bars, fades and rounded cards over them: smears, doubled rows, torn corners.
2. Frames that never show: type, click and scroll right after launch, after hiding and showing the window, and after sleep.
3. Text: Vietnamese accents in Geist, Japanese and Chinese in each interface language, emoji alone and in a line, bold and small text.
4. Glass and one-sided blurs: hard edges, wrong strength, not updating as the page moves beneath, blur in popups.
5. **Windows**: reset the driver (Win+Ctrl+Shift+B), and open a window during it. Both return to the GPU.
6. Scroll feel at 120 Hz on macOS: missed or doubled frames.
7. First launch: how long to the first window, and content drawn without its shader for a moment.
8. Long titles ending in an ellipsis: whole letters, and selection and caret at the end.
9. Large pictures and many favicons: missing, blurry, or shimmering.
10. Memory after an hour, and after hiding the window: both process and video memory.
11. **Windows** at 100, 125 and 150%: icon sharpness and text weight in light and dark.
12. **Windows**: resize quickly, minimize and return, the NVIDIA Game Filter on, two GPUs.
13. **Linux** without a usable GPU: the window draws.
14. A 5K window with several faded or blurred layers stays sharp (ASK-400).
15. Dashed underlines on links.

## 5. Unsure

- All of it is uncompiled. Likeliest breaks in `lib.rs`: borrows in `render_flat_taking`, and the Windows and Linux `cfg` blocks, which only a build on those systems checks.
- `lib.rs` `sync_tile` beside upstream's drawable path: read as never both for one frame. Only a frame trace will show it.
- `lib.rs` `renew_queue`: now waits for every direct frame (`finish_all_direct`), presented ones too. Upstream waits for the last only.
- `lib.rs` `SharedShaders` beside upstream's `compile.rs`: a shader could compile twice, which costs time, not pixels.
- `lib.rs`, the blur planner: our directional slots in upstream's halves. The pixel tests in `tests/` are the check.
- `zgx-text/src/prepared.rs` `recover`: relies on the host containing the panic (`contain::run_frame`).
- `zgx-text/src/font_cache.rs` `set_text_locale`: text already prepared, and upstream's kept words, keep their old faces until the cache is cleared.
- `zgx-text/src/text.rs` `spare_lines`: old lines go into a new buffer before its text is set, which relies on `set_text` replacing them all.
