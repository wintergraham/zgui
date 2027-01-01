---
section: added
---
- **An app decides whether Windows draws with Direct3D 11, GPU by GPU** (zgx-gpu's `direct3d11`, with the `d3d11` feature): it is asked just before the device is made and told when Direct3D 11 gives way. It now gives way too where the screen shows none of a window's presents, and where NVIDIA's Game Filter draws into them, which had filtered the same picture again at every present. Reports name Direct3D 11 and its driver.
