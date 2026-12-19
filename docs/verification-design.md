# Pre-LLM verification loop (Wave 1.2)

Status: the `verify` tool and the background run after each Build turn are
implemented; parse-error positions and the LSP quickfix step are follow-ups
(§6).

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
| 2. syntax | every changed `.rs` file through the confined `ruvi-harness-indexer` (`docs/cartography-design.md` §1, §3); a `parse_error`, `too_deep` or `not_utf8` skip is a failure | yes: the next steps would only repeat it, slower |
| 3. format | `cargo fmt --check` through the `shell_cargo` policy | no: formatting never hides a type error |
| 4. check | `cargo check --workspace --all-targets` through the `shell_cargo` policy (Zone C, `--offline`, JSON messages compacted by `collective::compact::cargo`) | last step |

- **Reuse, nothing new:** the git and cargo steps go through the same
  classifier and console broker as `shell_git` and `shell_cargo`, in the same
  Zone C with the agent's own `CARGO_TARGET_DIR`; the syntax step uses the same
  confined helper and untrusted-answer checks as the cartography. The daemon
  never links `syn` (decision 0009).
- **Plan mode:** the broker allows no build in Plan mode, so `check` is
  reported as skipped there; steps 1–3 still run.
- **Formatter only checks:** the `cargo` shim runs `fmt` only with `--check`
  (`docs/command-shims-design.md` §3), so step 3 names the files to reformat
  and changes nothing. Writing the formatted files would be a policy change of
  its own.
- **Output:** one line per step, failures first in their step, the full text
  of the git and cargo runs behind one `output_read` handle. Every line is
  cleaned and capped like the other compactors.

## 3. Cache and fingerprint

A report is kept per agent, keyed by `(fingerprint, mode)`, and returned
again, marked `(cached)`, while neither changes.

`fingerprint = SHA-256(HEAD oid, then for each changed path in byte order:
path, deleted flag, SHA-256 of its bytes)`. Paths come from step 1; files are
read by the daemon through `confine_path` and a size cap. Files git ignores
are not part of it: a build script that reads an ignored file can make a
cached `check` stale, which the agent fixes with any edit.

No fingerprint (and no cache) when a changed file is larger than the cap or
there are more changed files than the cap; the loop still runs.

The fingerprint is taken before and after `check`. A report is cached only
when both match, so an edit made while the check ran is never hidden behind
an old result.

This is the per-agent precursor of the `(tree_hash, cmd)` verification cache
shared through the `RepoCollective` (Wave 1.4, v2).

## 4. Background run after each Build turn

When a Build turn ends normally, the daemon starts the loop on a background
thread for that agent. The run takes a console lease like any other command
and fails quietly when the quota has none. One lock serializes the agent's
runs, so a `verify` call during a background run waits for it and then reads
its cached report when nothing changed: the agent's next turn usually finds
the answer ready, at no wall-clock cost.

## 5. Security notes

- Every program runs where it already runs today: git and cargo in Zone C,
  the parser in its own sandbox. The loop adds no new execution path.
- The daemon reads changed files of the agent's own worktree after
  `confine_path`. An agent racing a symlink swap between that check and the
  read could make the daemon read another file; nothing of its content reaches
  the agent beyond whether it parses (one bit) and a hash that stays in the
  daemon. Paths that are absolute or contain `..` are refused before any read.
- Paths and tool output are untrusted text: cleaned, capped, never used to
  build a command line.

## 6. Follow-ups

- **Parse-error position:** the helper's `parse_error` skip carries no line or
  column today. Adding them changes the helper wire format (`WIRE_VERSION`),
  so it ships as its own PR; until then the syntax step names the file only.
- **LSP quickfix:** applying Ruvi's LSP code actions needs a Plugin API to
  list and apply them; `editor/diagnostics` only reads. It waits for that Ruvi
  API.
- **Diagnostics:** once `editor/diagnostics` is reused (Wave 1.1), its errors
  for changed files can join the syntax step.
- **Into the next prompt:** handing the background report to the agent with
  its next prompt (instead of waiting for a `verify` call) touches the
  byte-stable prompt rules (`docs/memory-design.md` §7) and is left for later.
