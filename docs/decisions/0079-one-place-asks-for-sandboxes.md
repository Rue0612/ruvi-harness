# 0079. One place asks for every sandbox

Accepted, 2026-12-27. Since [0083](./0083-ruvi-makes-every-sandbox.md) `Sandboxes` asks Ruvi's service, so what it says about `bwrap` is history.

**Decision:** everything the daemon confines (agents, commands, sign-in, the model check, the indexer, proofs, file merges and the Git reader) is a `SandboxRequest`, and only `Sandboxes` knows how a sandbox is made.

- The request is plain data: program, arguments, the whole environment, working directory, the paths to read, write and run, what is mounted elsewhere, the network and the limits. What it doesn't list is denied.
- The network is nothing, or the proxy behind a socket. A shared network can't be written down.
- `Sandboxes` always adds the rest: its own namespaces, Landlock, the system call filter, and an end together with the daemon. It finds `bwrap` in the daemon's `PATH` only, and gives it no environment of the daemon.
- A started sandbox is its pipes and its end. Time limits stay with whoever asked.
- Every sandbox starts from one thread that lives as long as the daemon, because `bwrap` ends with the thread that started it.
- What helps the program inside (the proxy relay, the shims, covering a worktree's files) stays with the harness and is only part of the request.

**How it is kept:** `tests/sandboxes` runs each use, with the options that change its sandbox, and compares exactly what it asks `bwrap` for with `tests/sandboxes/recorded`, so a change in what one lets through shows in the diff of a pull request. Clippy refuses `Command::new` in the crates of the daemon, so each place that may start a program says so and why. Git and `date`, which the daemon runs itself, come from `computer.rs`: only from the absolute directories of its own `PATH`.

**Why:** Ruvi will run the harness's service in a sandbox of its own, where it can't make others. Another process will then answer the same requests, and only `Sandboxes` changes.

**Rejected:**
- A request with `bwrap` options: whoever answers it would have to trust them, or parse them.
- Leave each part to build its own sandbox: a rule added in one is easy to miss in another.
