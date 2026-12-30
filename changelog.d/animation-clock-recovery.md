---
section: fixed
---
- **Animations and timers keep running after a contained panic** (zgx-script). A layout failure during an animation could leave later fades invisible and timers waiting until the view was reopened.
