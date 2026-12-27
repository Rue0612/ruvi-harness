# 0072. The harness builds small

Accepted, 2026-12-27. You chose 1.8 GB for each agent over 3.6 GB with faster rebuilds.

**Decision:** every Cargo command the harness runs, for an agent or a review, builds without debug info and without incremental data. It sets this in the command's environment, so it works in any project and changes none.
- **What a review builds goes when its checks end.** Only the tests on broken code build with incremental data, because each is a small change to the last one.
- **When a file passes the sandbox's limit of 256 MiB,** the agent reads so, instead of only the linker's error.

**Why:** an agent has no debugger, and debug info is most of a build. A panic still tells its file and line. Measured on Ruvi (all tests and Clippy, 4 cores):

| | Disk | Build again after a change |
|---|---|---|
| Before | 8.4 GB, and the largest binary passed the file limit | not measured |
| No debug info | 3.6 GB | 3 to 8 s |
| No debug info and no incremental data | 1.8 GB | 11 to 25 s |

**Rejected:**
- A setting in each project's `Cargo.toml`: the project would change for the harness.
- Raise the file limit: it stops a command that fills the disk, and the builds would stay large.
- One build shared by all agents: an agent could change what another runs, and most of a build is test binaries, which are not shared.

**Limits:**
- A backtrace names functions, without lines.
- The next review builds again from nothing.
- A project whose binaries pass 256 MiB without debug info still can't be built.
