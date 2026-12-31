---
section: added
---
- **A pinch magnifies a view in place, as a browser's does a page** (zgx, Luau): `View::pinch_zoom(state)` and `pinch_zoom = state` magnify it about the fingers, 1 to 5 times, with nothing laid out again. Two fingers scroll it first, then what is under them once it is at its edge; a double tap of two fingers (macOS) zooms to what is under them and back. It draws at its scale once it rests, and only what of it shows. `el:window_bounds()` is where an element shows, for what hangs from one.
