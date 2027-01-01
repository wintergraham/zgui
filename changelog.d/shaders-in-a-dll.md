---
section: performance
---
- **An app's shaders no longer keep their source in memory on Direct3D 12 where zgx is built into a DLL** (zgx-gpu): with no executable of its own to start as a compiler, each fill and layer shader went through wgpu whole, about 250 KB of parsed shader and its HLSL kept with every pipeline. They now compile in the process as the others do in theirs, handed to wgpu as bytecode, and every such pipeline shares one vertex shader. Direct3D 11 keeps what it compiles there between launches, where it compiled every shader at each.
- **Direct3D 12's compiled shaders aren't held in memory as well as on disk** (zgx-gpu's wgpu-hal).
