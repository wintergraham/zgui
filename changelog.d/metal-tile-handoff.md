---
section: performance
---
- **macOS windows can present sooner** (zgx-gpu). A fill declared before the first frame can start its Metal pipeline as soon as painting requests it. IOSurface tiles drawn through wgpu can use the same Metal scheduling fence as direct frames. Set `ZGX_PRESENT_LOG=1` to see why a frame used wgpu.
