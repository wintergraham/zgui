---
section: performance
---
- Windows, the experimental Direct3D 11 renderer: an app's shaders are made on the compile thread, as on Direct3D 12. The driver compiles them for the GPU as they are made, and the first frame drawing one waited for that: 56 ms in the first window opened after launch.
