---
section: fixed
---
- Windows, the experimental Direct3D 11 renderer (`ZGX_D3D11=1`): a window with native views draws what lies above them, and popup windows draw. Both presented through wgpu's swap chain, which needs Direct3D 12, so every frame with such paint failed. It draws on the GPU Direct3D 12 would choose, not always the low-power one, and its window is no longer taken for one drawn in software, which made its renderer again and drew fewer frames.
