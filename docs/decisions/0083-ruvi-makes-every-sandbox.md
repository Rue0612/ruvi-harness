# 0083. Ruvi's service makes every sandbox

Accepted, 2026-12-27. Changes how [0079](./0079-one-place-asks-for-sandboxes.md) makes a sandbox and who starts the daemon of [0074](./0074-one-daemon-that-ends-cleanly.md) and [0082](./0082-ruvi-lets-the-clients-in.md).

**Decision:**
- **`Sandboxes` asks Ruvi's service** (`ruvi-services`) for each sandbox: one connection to the socket in `RUVI_SERVICES`, one request, and the sandbox ends when that connection closes. The harness has no code left that makes one, and doesn't look for bubblewrap.
- **Nothing starts without it.** No service, a refusal or a broken answer is an error that says why. So is a program that never ran in its sandbox: it has no exit code, so nobody takes one for its answer.
- **A sandbox never has more than the harness.** The harness runs in a sandbox itself, and Ruvi refuses a request that names anything outside it.
- **Ruvi decides how a sandbox is made:** Landlock, the system call filter ([0011](./0011-zone-system-call-filter.md)) and which bubblewrap. It refuses versions older than 0.12.
- **`ruvi-harnessd zone-relay`** stands between an agent and its proxy inside the sandbox. It adds rules of its own that only narrow it: the program reaches the relay's port and no other, and creates no Unix socket.
- **Only Ruvi starts the daemon.** Without `RUVI_SERVICES` it ends. It never listens, so `--socket` and `ruvi-harnessd stop` are gone. Closing Ruvi, or `:Harness restart`, ends it.
- **Agents see no file of yours outside the project.** The harness doesn't see them either, so `home_files` and `tool_paths` in an agent's table are errors that name the option, and a `command` that isn't in your `PATH` or installed by Ruvi doesn't start. In a driver's own table `tool_paths` has no effect, and `home_files` is an error. The program Ruvi installed ([0059](./0059-the-program-ruvi-installed-comes-first.md)) and the harness's own login ([0058](./0058-a-login-only-for-the-agents.md)) stay.

**Tests:** `tests/sandboxes` records what each use asks for, with the test in the place of Ruvi's service. The tests that need a real sandbox run beside the real one, from the pinned commit of Ruvi (`scripts/with-ruvi-service.sh`). They are skipped without it, and fail in CI. `tests/inside_ruvi.rs` goes the whole way in a real Ruvi, with a scripted agent.

**Why:** a sandbox can't make others, and the harness now runs in one. One program that makes sandboxes is also easier to keep right than two.

**Rejected:**
- Keep the old way for when Ruvi isn't there: agents would run under whichever of the two is weaker.
- Give the harness the paths an agent's table names: a wrong line there would open your home to it.

**Limits:**
- An API key in a file of yours can't be read, so `inject` works only with a `value_file` that the harness sees.
- The harness needs Linux.
- Ruvi gives a service up to 64 sandboxes at once, and a sandbox up to 256 paths and mounts. Each nested `.env` file takes one, so in a project with more of them than that no command runs, and the error says that there are too many paths.
