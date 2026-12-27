"""Who resolves which conflicted file. `python3 port/assign.py <area>` lists an area's files; no argument prints totals."""
import sys, pathlib
root = pathlib.Path(__file__).resolve().parent.parent
RULES = [  # first match wins
 ("gpu-core", ["crates/zgx-gpu/src/lib.rs","crates/zgx-gpu/src/text.rs","crates/zgx-gpu/src/prepared.rs","crates/zgx-gpu/src/font_cache.rs","crates/zgx-gpu/Cargo.toml"]),
 ("gpu-rest", ["crates/zgx-gpu/","vendor/cosmic-text/","vendor/wgpu-hal/"]),
 ("core-scene", ["crates/zgx/src/"+f for f in ("scene.rs","input.rs","input_drag.rs","reactive.rs","selection.rs","semantics.rs","elastic.rs","native_view.rs","web_view.rs","style.rs","platform.rs","lib.rs","decoration.rs")]
   + ["crates/zgx/tests/"+f for f in ("selectable_text.rs","scroll_latching.rs","native_views.rs","elastic_scrolling.rs","cursors.rs","paint/","layout_automatic_minimum.rs")]),
 ("core-widgets", ["crates/zgx/"]),
 ("desktop-app", ["crates/zgx-desktop/src/"+f for f in ("application.rs","frame_source.rs","wheel_tape.rs","scroll_resample.rs","raster.rs","lib.rs","native_host/")] + ["crates/zgx-desktop/Cargo.toml"]),
 ("desktop-shell", ["crates/zgx-desktop/","vendor/winit/","vendor/accesskit_macos/","docs/"]),
 ("script-node", ["crates/zgx-script/src/"+f for f in ("lib.rs","lower.rs","node.rs","element.rs","driver.rs","lint.rs")] + ["crates/zgx-script/Cargo.toml"]),
 ("script-rest", ["crates/zgx-script/"]),
]
def area(f):
    return next(a for a, ps in RULES if any(f == p or (p.endswith("/") and f.startswith(p)) for p in ps))
rows = [l.split(None, 1) for l in (root/"port/conflicts-by-file.txt").read_text().splitlines()]
if len(sys.argv) > 1:
    for n, f in rows:
        if area(f) == sys.argv[1]: print(n, f)
else:
    t = {}
    for n, f in rows:
        c = t.setdefault(area(f), [0, 0]); c[0] += int(n); c[1] += 1
    for a, _ in RULES: print(f"{a:14} {t[a][0]:4} conflicts {t[a][1]:3} files")
