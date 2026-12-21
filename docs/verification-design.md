# Pre-LLM verification loop (Wave 1.2)

Status: the `verify` tool is implemented; parse-error positions and the LSP
quickfix step are follow-ups (§6). Where a choice had a safer option, the
safer one was taken (Rue, 2026-12-19: "always the safest"); each such choice
is marked **Safest** below with what was rejected.

## 1. Goal

Answer "does the worktree still build?" with deterministic tools before an
agent spends tokens on it. Every step runs at **0 LLM tokens**, the cheapest
first, and the agent reads one compact report instead of raw tool output
(`docs/memory-design.md` §7, "Compact at the source").

## 2. The `verify` tool

One agent-facing MCP tool on the per-agent socket, next to `shell_cargo` and
`shell_git`. It takes no arguments: the daemon decides what to check, so an
agent cannot steer the loop at files outside its worktree.

Steps, in order:

| Step | Runs | Stops the loop on failure |
|------|------|---------------------------|
| 1. changes | `git status --porcelain=v2 --branch -z --untracked-files=all` through the `shell_git` policy (Zone C, read-only, safety arguments) | yes (nothing to verify against) |
| 2. syntax | every changed `.rs` file, read in Zone C (§5), through the confined `ruvi-harness-indexer` (`docs/cartography-design.md` §1, §3); a `parse_error` or `too_deep` skip is a failure | yes: the next steps would only repeat it, slower |
| 3. format | `cargo fmt --check` through the `shell_cargo` policy | no: formatting never hides a type error |
| 4. check | `cargo check --workspace --all-targets` through the `shell_cargo` policy (Zone C, `--offline`, JSON messages compacted by `collective::compact::cargo`) | last step |

- **Reuse, nothing new:** the git and cargo steps go through the same
  classifier and console broker as `shell_git` and `shell_cargo`, in the same
  Zone C with the agent's own `CARGO_TARGET_DIR`; the syntax step uses the same
  confined helper and untrusted-answer checks as the cartography. The daemon
  never links `syn` (decision 0009).
- **Plan mode:** the broker allows no build in Plan mode, so `check` is
  reported as skipped there; steps 1–3 still run.
- **Safest: the formatter only checks.** The `cargo` shim runs `fmt` only
  with `--check` (`docs/command-shims-design.md` §3), so step 3 names the
  files to reformat and changes nothing. Rejected: running `cargo fmt` for
  the agent in Build mode, which would let the loop write the worktree.
- **Safest: the loop runs only when the agent calls `verify`.** `cargo
  check` runs the repository's build scripts and proc macros, so it runs
  only on the agent's own call, under the same console broker rule as
  `shell_cargo check`. Rejected: a background run after each Build turn,
  which would run repository code that nobody asked for.
- **Output:** one line per step, failures first in their step, the full text
  of the git and cargo runs behind one `output_read` handle. Every line is
  cleaned and capped like the other compactors.

## 3. Cache and fingerprint

A report is kept per agent, keyed by `(fingerprint, mode)`, and returned
again, marked `(cached)`, while neither changes.

`fingerprint = SHA-256(HEAD oid, then for each changed path in byte order:
path, deleted flag, SHA-256 of its content)`. Paths come from step 1; the
content digests come from `sha256sum -z -- <paths>` run in Zone C (§5).
Files git ignores are not part of it: a build script that reads an ignored
file can make a cached `check` stale, which the agent fixes with any edit.

No fingerprint (and no cache) when a changed path cannot be hashed (a
directory, an unreadable file) or there are more changed paths than the cap;
the loop still runs.

The fingerprint is taken before and after `check`. A report is cached only
when both match, so an edit made while the check ran is never hidden behind
an old result.

This is the per-agent precursor of the `(tree_hash, cmd)` verification cache
shared through the `RepoCollective` (Wave 1.4, v2).

## 4. When it runs

Only when the agent calls `verify` (§2). Runs of one agent never overlap: a
lock is held for the whole run, so a second call waits and then reads the
cached report when nothing changed.

## 5. Security notes

- Every program runs where it already runs today: git and cargo in Zone C,
  the parser in its own sandbox. The loop adds no new execution path.
- **Safest: the daemon never opens a worktree file.** Changed files are
  hashed (`sha256sum -z --`) and read (`head -c <limit> --`, one file per
  run) by read-only programs in the agent's Zone C, with a cleared
  environment: a symlink to anything outside the worktree finds nothing to
  read, and an oversized file is cut at the parser helper's limit. Rejected:
  reading in the daemon after `confine_path`, where a symlink swapped
  between the check and the read could make the TCB read another file.
  Paths that are absolute or contain `.`/`..` are refused before any run, and
  `--` keeps a path starting with `-` a path.
- Text read through Zone C is decoded lossily, so a file that is not UTF-8
  parses as its replacement text; `cargo check` reports it.
- Paths and tool output are untrusted text: cleaned, capped, never used to
  build a command line.

## 6. Follow-ups

- **Parse-error position (done):** the helper's `parse_error` skip carries
  `at: { line, column }`, both counted from 1, the column in characters
  (wire version 3). The daemon keeps it only on a parse error with both
  numbers above 0, and the syntax step names `path:line:column`.
- **LSP quickfix:** applying Ruvi's LSP code actions needs a Plugin API to
  list and apply them; `editor/diagnostics` only reads. It waits for that Ruvi
  API.
- **Diagnostics:** once `editor/diagnostics` is reused (Wave 1.1), its errors
  for changed files can join the syntax step.
