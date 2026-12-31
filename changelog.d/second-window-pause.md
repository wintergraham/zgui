---
section: performance
---
- **A window opened later no longer compiles the interface's scripts again** (zgx-script): `precompile` keeps the bytecode for as long as the app runs, where each script's went to the first window that loaded it. The others compiled everything on the main thread, half of the 0.36 s a second window held the first one for on Windows. The sources it was compiled from no longer stay in memory beside it.
- **Windows doesn't stand still for the first image with an effect** (zgx-gpu, Direct3D 12): its shader compiled on the main thread as the first frame drew one, 0.35 s with none kept from an earlier launch. The launch now makes it on the thread that makes the blur's, once for every window.
