---
section: changed
---
- **What a module makes at its top level is its script's, whatever required it first** (zgx-script): a module first required in an effect, a computed or a component had its timers, effects and cleanups owned by that run or that instance, so a `ui.every` in a shared module stopped as the effect ran again, for everyone who had required it. The module now runs outside whatever requires it, and what it reads as it loads isn't followed there. `ui.use_state` and `ui.use_context` at a module's top level are errors wherever it's required. Its `ui.on_mount` still runs as the component requiring it mounts.
