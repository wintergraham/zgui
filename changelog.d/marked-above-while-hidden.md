---
section: fixed
---
- **A debug build no longer stops on a change to what was faded under a hidden view** (zgx): "a walk ended at …, marked, but … above it isn't". What is marked for layout under a hidden view stays marked until it shows, but leaves the frame's queue; the check asked for both of everything above a change. It asks for the marks, which are what a layout reads. Layout was right before and is the same.
