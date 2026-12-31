# Verification design

Built: agents call `verify` to know if the worktree still builds, at 0 tokens. Code cites the section numbers.

## 1. Goal

One short answer instead of raw tool output, cheapest check first.

## 2. The `verify` tool

It takes no arguments, so an agent can't point it at other files.

| Step | Runs | If it fails |
|---|---|---|
| 1. Changes | `git status`, read-only | Stops |
| 2. Syntax | Each changed `.rs` file, through the parser helper | Stops |
| 3. Format | `cargo fmt --check` | Goes on |
| 4. Check | `cargo check --workspace --all-targets`, offline | Last step |

- It uses the same rules and sandboxes as `shell_git` and `shell_cargo`. Plan mode skips step 4.
- One line per step, failures first, with the full output behind an `output_read` handle.

**Rejected:**
- Format the code instead of checking it: the tool would change files.
- Run after every turn: `cargo check` runs the repository's build scripts, and nobody asked for that.

## 3. Cache

- A report is kept for each agent, by `(fingerprint, mode)`, and comes back marked `(cached)`.
- `fingerprint = SHA-256(HEAD, then each changed path in order: path, deleted flag, SHA-256 of its content)`.
- It's taken before and after the check, and cached only if both match.
- No cache when a file can't be hashed or there are too many, or when a step couldn't run, such as the check without a downloaded crate.
- Ignored files don't count, so a build script that reads one can leave an old report. Any edit fixes that.
- `shell_cargo` does the same with `cargo test`, for one agent and the same arguments: tests that all passed don't run again until a file changes. A failure always runs again ([decision 0122](./decisions/0122-an-agent-runs-a-passing-test-once.md)).

**Rejected:** one agent using the report or the test results of another, as Ruvi's decision 0016 planned (2026-12-30). The answer is as short either way, so it saves time and no tokens. And an agent could change an ignored file, such as a built one, so that others read a false pass.

## 4. When it runs

Only when the agent calls it, one at a time for each agent.

## 5. Security

- The daemon never opens a worktree file. `sha256sum` and `head` read them in Zone C, so a symlink to the outside finds nothing. Rejected: reading in the daemon after a path check, because a symlink can be swapped in between.
- Absolute paths, `.` and `..` are refused.
- Paths and output are cleaned, limited and never used to build a command.
- Text that isn't UTF-8 is replaced. `cargo check` reports it.

## 6. Later

- Apply LSP quickfixes, when Ruvi's API can.
- Use `editor/diagnostics` in the syntax step.
