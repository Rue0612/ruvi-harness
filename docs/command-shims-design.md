# Command shims design

Accepted and built. In Zone A, `git`, `cargo` and the Rust toolchain are replaced by a small program that asks the daemon to run the command. Code cites the section numbers.

## 1. Why

- The real `git` in Zone A would run the repository's hooks, `core.fsmonitor`, pager and textconv.
- Full output fills the agent's context with progress lines and passing tests.

A shim protects only if the agent can't reach the real program, and the command runs outside Zone A.

## 2. How it works

### 2.1 Where the command runs

In the daemon's sandboxes, never in Zone A. The daemon checks the arguments first.

**Rejected:** a hidden real `git` in Zone A. The agent could call it directly.

### 2.2 Transport

The shim calls `shell_git` or `shell_cargo` on the agent's own MCP socket. Agents can call them directly too.

**Rejected:** a separate `shim.sock`: another protocol to version and fuzz.

### 2.3 The program

**a. Chosen:** `ruvi-harnessd` itself, which acts by the name it was started with. It's already in Zone A. It starts in 1.7 ms (p50) and 2.6 ms (p99).

**b. Rejected:** a small `ruvi-harness-shim` crate: a sixth crate and one more file per release. Reopen it if p99 passes 50 ms.

### 2.4 Hiding the real programs

- The shim is mounted read-only over **every** copy in `PATH`, and an empty directory over `git --exec-path`.
- If a copy can't be covered, or the agent can write to it, the agent doesn't start.
- `cargo` goes to `shell_cargo`. Everything else from rustup (`rustc`, `rustfmt`, `clippy-driver`, `rust-analyzer` and so on) prints one line that names the `cargo` command to use.
- If the toolchain's home is mounted in Zone A, agents don't start.
- Exit codes: the command's own (`_meta["ruvi-harness/exitCode"]`), 126 if refused, 125 if there's none (signal, time limit, no answer).
- Commands run at the root of the worktree.

**Rejected:** leaving rustup's links uncovered, a `PATH` directory with shims (easy to go around), and one tool per program (more to keep safe, nothing gained).

## 3. Behavior

- **`git`:** `classify_git` decides. Allowed commands run with safe arguments. Others print one fixed line with the alternative and run nothing. **Never a silent rewrite.**
- **`cargo`:** `check`, `test`, `clippy` and `fmt --check` run offline in Zone C, with the agent's own `CARGO_TARGET_DIR`. Anything else is refused. Your `~/.cargo/config.toml` doesn't apply there, because it can hold tokens: put settings the build needs in the project's `.cargo/config.toml`.
- **Output:** the short version, then `full output: output_read <handle>`.

## 4. Steps, all done

1. `output_read`: full outputs, in memory only, for each agent, with limits on count and size. Handles are `out-1`, `out-2`: the socket is the agent's own, so guessing one gives nothing.
2. `shell_git` and the `git` shim, tested on a hostile repository.
3. `shell_cargo` and the `cargo` shim.

## 5. Reopen if

- An agent brings its own `git`, or checks where it is. Its driver must then set `PATH`, which protects less.
- Extra MCP tools make agents choose worse.
