# 0053. The plugin starts with Ruvi

Accepted, 2026-12-26. Changed by [0085](./0085-open-ruvis-tell-each-other.md): with `teams` off it still tells the other Ruvis what its agents do, and lists what waits there.

**Decision:** the manifest says `startup = true`: Ruvi starts the plugin right after the first screen, in every window. With `teams` on it lists at once what the teams wait for. With `teams` off it says and does nothing until first used, and problems with its config or grants wait for that use.

**Why:** what the teams wait for must be in the pending list before the harness is used in a window. The line is the one plugins already use, and it is simple to read.

**Measured:** median first screen, 60 starts each on one Linux machine without bubblewrap: 3.8 ms without the harness, 3.8 ms starting on use, 4.0 ms starting with Ruvi. The difference is within the noise. The idle process uses about 5 MB.

**Rejected:**
- A Ruvi manifest key that starts a plugin only when one of its options is on: saves the idle process, but is one more thing to read and needs a newer Ruvi.
- A separate load-time setting with its condition: the same, with a new name.
