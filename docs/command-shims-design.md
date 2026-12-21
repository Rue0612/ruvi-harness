# Command shims in Zone A (Wave 1.2): design proposal

- Status: **accepted** (merged in #51). Done: `output_read`, `shell_cargo`,
  `shell_git`, and the `git` and `cargo` shims with their Zone A mounts.
- Scope: `TASKS.md` Wave 1.2, "Mount read-only command shims (`git`, `cargo`, …)
  in Zone A"; `docs/memory-design.md` §7 (compact at the source) and §8.
- Already merged: the `git` classification policy
  (`ruvi-harness-sandbox::git_shim`, #39) and the output compactors
  (`collective::compact`, #49).

## 1. Problem

External agents (Claude Code, ACP agents) run `git` and `cargo` through their
own shell tool inside Zone A. Today that means:

- the real `git` runs in Zone A, so a hostile repository's `core.fsmonitor`,
  hooks, pager, external diff or textconv run inside the agent's sandbox
  (confined, but still repository code next to the agent's egress relay);
- the full output enters the agent's context, which is where most avoidable
  tokens go (`cargo build` progress, repeated warnings, passing tests).

A shim fixes both only if the agent **cannot reach the real binary** and the
command **runs outside Zone A**. A shim that runs the real binary inside
Zone A is advisory: anything the shim can execute, the agent can execute.

## 2. Decisions to make

### 2.1 Where the real command runs

| Option | For | Against |
| :--- | :--- | :--- |
| a. In Zone A: the shim classifies, then execs a hidden real `git` | No transport; simplest | Not enforcement: the agent can run the hidden path itself. Repository helpers still run in Zone A |
| **b. In the daemon: the shim forwards `argv` + cwd; the daemon classifies and runs it confined** | Real enforcement; `git` runs like the cartography git reader (cleared env, Landlock, safety args); `cargo` goes to Zone C (Tier 1, offline); the full text stays in Zone B for `output_read` | Needs a transport from Zone A to the daemon |

**Recommendation: b.** It is the only option where the policy in `git_shim`
actually binds, and the only one where the `output_read` handle can resolve
(the full text must live in Zone B, §7).

### 2.2 Transport

| Option | For | Against |
| :--- | :--- | :--- |
| **a. Reuse the per-agent MCP socket (Wave 1.4, #41/#42): the shim is a tiny MCP client calling tools `shell_git` / `shell_cargo`** | No new wire protocol, socket or mount; the socket already identifies the agent (the agent never sends its id); agents that speak MCP can call the same tools directly | Tool schemas grow (byte-stable, sorted: §7 rule 1) |
| b. A new per-agent `shim.sock` with its own small protocol | Independent of MCP | New socket, mount and wire format to version and fuzz |

**Recommendation: a.** Same security boundary, nothing new to version.

### 2.3 Which executable is the shim

| Option | For | Against |
| :--- | :--- | :--- |
| **a. Multi-call on argv[0] in the trampoline binary already mounted in Zone A (`ruvi-harnessd`, which already serves `sandbox-exec`)** | No new crate (decision 0009 stays at five), no new release artifact, the binary is already in Zone A read-only | A large binary starts per call (a few ms; measured before merge) |
| b. A new `ruvi-harness-shim` crate/binary | Tiny and fast | A sixth crate and a new release artifact per platform: a boundary change |

**Recommendation: a**, with a startup measurement in the PR. Revisit only if
p99 startup exceeds the 50 ms tool-call gate (§8 of the memory design).
Measured for the `git` shim (release build, 300 runs against a socket that
answers at once): p50 1.7 ms, p99 2.6 ms.

### 2.4 Hiding the real binaries

bwrap can mount a file over a file. The daemon resolves every shimmed name in
the agent's `PATH` and **read-only binds the shim over each resolved file**
(the existing "host files mounted read-only at another path" list in
`ZoneASpec`). Git's own helper directory (`git --exec-path`, for example
`/usr/lib/git-core`) is covered with the existing empty read-only directory,
because `git-core/git` is a second copy of git.

Fail closed: if a shimmed name resolves to a path that cannot be covered, the
agent does not start (same rule as the worktree guards). Every copy on `PATH`
is covered, not only the first, and a copy the agent can write to (worktree,
private tmp) cannot be covered, so it stops the launch. The shim reads the
command's exit status from the tool result's `_meta["ruvi-harness/exitCode"]`;
a refused command exits with 126, and a command with no status (signal, time
limit, no answer) with 125. Commands run at the worktree root.

Rust toolchain (Rue, 2026-12-19: "Tudo fica na zona C", "sempre o mais
seguro"): no real toolchain binary stays in Zone A. `cargo` goes to
`shell_cargo`; every other program rustup installs (`rustc`, `rustfmt`,
`rustdoc`, `cargo-clippy`, `clippy-driver`, `rustup`, `rust-analyzer`, ...)
is covered by the same shim and answers one fixed line naming the `cargo`
command to use, exiting 126. rustup's links point at rustup itself, so the
mount lands there and covers them all at once. Shims refuse to start when
the toolchain home is mounted in Zone A, because the real toolchains there
could be named by their full path. Rejected: leaving rustup's links
uncovered (relies on Zone A never seeing `~/.rustup`), a `PATH` directory of
shims (advisory only), one Zone C tool per program (more to review and to
keep safe for no new ability).

## 3. Behaviour (from the merged policy and compactors)

- `git`: `classify_git` decides. Allowed subcommands run for real with
  `GIT_SHIM_SAFETY_ARGS`; forbidden ones print one fixed deny line naming the
  alternative and run nothing, **never a silent rewrite**.
- `cargo`: `check`, `build`, `test`, `clippy`, `fmt --check` go to Zone C
  (Tier 1, `--offline`, the agent's `CARGO_TARGET_DIR`), with
  `--message-format=json` added for `check`/`build`/`clippy` so
  `compact_cargo_json` can read it. Anything else (`add`, `install`,
  `publish`, `fetch`, network) gets a fixed deny line or a Tier 2 ask
  (ADR 0004 path), never a silent run.
- Output: the compact rendering, then one line
  `full output: output_read <handle>`. The full stdout/stderr stays in the
  daemon.
- Exit status: the real command's status; a denied command exits with one
  fixed named status.

## 4. Smallest first PR after approval

1. `output_read` store in the daemon: per agent, in memory only, bounded
   (count and bytes, oldest dropped), never written to disk (no new on-disk
   format). Handles are sequential per agent (`out-1`, `out-2`, ...): each
   store is reached only through its agent's own socket, so a handle grants
   nothing a guess could steal, and sequential handles keep tool output
   byte-stable for the model's prompt cache.
2. `shell_git` MCP tool + the argv[0] `git` shim + the bind-over in Zone A,
   with the hostile-repository integration test reused from the git reader
   (fsmonitor, hooks, pager, textconv must not run; deny lines exact).
3. `shell_cargo` in a second PR.

## 5. What would change these recommendations

- An agent that cannot run a binary mounted over its usual path (static
  check of `git` location, or a bundled git): then 2.4 fails for that agent
  and its driver must set `PATH` instead (advisory only, documented as such).
- Shim startup above the 50 ms gate: then 2.3b.
- MCP tool count hurting agents' tool selection measurably: then 2.2b.
