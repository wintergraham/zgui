# compile

The joined tree: making it compile, then making zgx's own tests pass.

**State: nothing compiled yet.** The builder VM had 2.4 GB free, so the first `cargo check -p zgx` never got past the sync. What is below was found by reading: a script comparing the merged tree's items, literals, signatures and `mod` lines with both parents, and a look at each hit. `cargo check` has confirmed none of it.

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

## 2. Behaviour changed

None.

## 3. Tests changed

None by expectation. One duplicate removed (above).

## 4. Open

- `crates/zgx-gpu/tests/{emoji,cjk_fallback,progressive_blur}.rs` are ours. Upstream turned `autotests` off and lists each test file in `tests/<area>/main.rs`; nothing lists these three, so they don't run. To list after gpu-rest is merged, if it didn't.
- `warm::gated` is called by zgx-gpu's `lib.rs` and is gpu-rest's to define. `metal_frame.rs` still has both sides' signatures.
- Windows with Direct3D 11: GPU views look for the low power adapter, while the Direct3D 12 path may choose the high performance one (`power_preference`). As upstream; not changed.
