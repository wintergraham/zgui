---
section: fixed
---
- **Windows: a window whose frames are on the screen keeps its own swap chain** (zgx-desktop). On some PCs the compositor's statistics never count a present, so about four seconds after it opened such a window was taken for one that shows nothing: its renderer was made again on wgpu's swap chain, blank for a moment and with a copy of every frame from then on. The screen is now compared with what was presented first; only a window it shows nothing of changes over.
