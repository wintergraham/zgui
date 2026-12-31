---
section: performance
---
- **macOS windows can present sooner** (zgx-gpu). The first declared fills warm both pipelines. IOSurface tiles drawn through wgpu can use the same Metal scheduling fence as direct frames. Set `ZGX_PRESENT_LOG=1` to see why a frame used wgpu.
