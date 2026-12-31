---
section: fixed
---
- Windows, the experimental Direct3D 11 renderer: a window keeps its shader fills when a plane or popup over it goes idle. That renderer let go of every compiled shader it didn't draw itself, the window's too, whose next frame then drew its boxes' plain colours; and a buffer catching up with the shown one was cut to the last rectangle another renderer had drawn in, or to nothing, so the plain colours stayed. A window tinted by a gradient turned white.
