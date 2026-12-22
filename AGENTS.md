# Ruvi Harness Agent Guidelines

Canonical specifications: `ARCHITECTURE.md` (its header lists the [`Rue0612/ruvi` ADRs](https://github.com/Rue0612/ruvi/tree/main/docs/decisions) that apply here), `TASKS.md`, `deny.toml`. Local harness decisions: `docs/decisions/`.

## Communication & Language

Talk to Rue in **Portuguese**. Write code, comments, identifiers, `rustdoc` and repository docs in **English**.

## Operational Rules

1. **Explain Before Any Permission Prompt:** Before any action that triggers a permission prompt (especially `BypassSandbox: true`, network access, `cargo fetch`, `git push`, `gh pr create`, dependency updates/installs), explain in Portuguese *what* command and *why*, and wait for Rue's explicit go-ahead. Stay inside the sandbox by default.
2. **Zero Known CVEs:** Never introduce or update a dependency with a known advisory. After any approved crate add/update, run `cargo deny check advisories` and `cargo deny --offline check licenses bans sources`, and report any advisory at once.
3. **Dependency Policy:** Add a crate only when `std` or an existing dependency cannot do the job. It must be widely used or from a well-known maintainer (e.g. BurntSushi, dtolnay, tokio-rs, rust-lang, rustls, tree-sitter), released within roughly the last year, and licensed per rule 6. Prefer pure Rust; disable default features and enable only what is used. Never: a git or path dependency from outside the workspace, `[advisories] ignore` (keep it `[]`), or a crate `cargo deny` flags as vulnerable, unmaintained or yanked. Justify each new dependency in the PR description. A new dependency is hard to reverse: propose it and wait for Rue.
4. **Five-Crate Acyclic Boundaries & `collective` Independence (Rue, 2026-12-14; fifth crate 2026-12-17, decision 0009):** Keep the graph `collective`, `ruvi-harness-sandbox` ← `ruvi-harnessd` ← `ruvi-harness`, and `collective` ← `ruvi-harness-indexer`, acyclic:
   - `collective`: **zero** dependency on `ruvi`, `ruvi-harnessd`, `ruvi-harness-sandbox` or LLM SDKs; configurable `--data-dir`; passes `cargo test -p collective --locked` standalone, so it can move to its own repository once `v1`/`v2` formats stabilize.
   - `ruvi-harness-sandbox`: pure security crate, no UI or LLM logic.
   - `ruvi-harnessd`: user-level supervisor daemon (Zone B, TCB); reads `~/.config/ruvi/config.toml` directly as trusted policy and never trusts repository-local configs for permissions or budgets.
   - `ruvi-harness`: thin Ruvi plugin bridging Plugin API v1 to `ruvi-harnessd`.
   - `ruvi-harness-indexer`: the confined `syn` parser helper executable (blobs on stdin, symbol records on stdout). Nothing depends on it; `ruvi-harnessd` runs it sandboxed and never links `syn` (CI checks `cargo tree -p ruvi-harnessd`).
5. **Architecture & Gates:** Keep Rust 2024, `#![forbid(unsafe_code)]` workspace-wide, zero telemetry (100% local by default), and zero impact on Ruvi's cold-start budget.
6. **Licenses (Rue, 2026-12-11):** Dependencies must be MIT, Apache-2.0 or a permissive equivalent in the `deny.toml` allow list; no MPL, GPL or other copyleft. CI enforces it (`[licenses] allow`, no `exceptions`).
7. **No Magic Numbers:** Every meaningful value is a named constant. Make a value configurable only when it really varies between environments or users (KISS/YAGNI).
8. **No npm, Verified Tools:** The harness and its tooling never use npm. Install external tools only from official release binaries with verified checksums or via `cargo install --locked`; otherwise tell the user to use their system package manager. The harness never calls a system package manager itself.
9. **Small Files and Functions (Rue, 2026-12-13):** `.rs` files ≤ 500 lines, functions ≤ 100 lines of code, so everything can be reviewed by hand. Split along natural seams (child modules, one `impl` per concern); tests in their own file count separately. If a change would cross a limit, split first in a move-only commit. Enforced by `crates/ruvi-harness/tests/file_size_limits.rs` with the CI `file-size` job, and `clippy::too_many_lines` (threshold in `clippy.toml`). Never add an `expect` or `allow` for these limits.
10. **Zero-Trust Security Invariants (Rue, 2026-12-14):** Treat every agent, driver, repository script and console command as potentially malicious ("virus model"). Fail closed: never run an agent or console command unconfined by surprise. Never trust `.git` files inside worktrees, never run repository git hooks or `core.fsmonitor`, never trust repo-local permission or hook overrides. Validate egress hostnames with a single-parse strict ASCII parser; enforce Plan vs. Build read-only mode by omitting write tools from the active tool schema; keep the `0700` Unix socket + `SO_PEERCRED` check as the default local daemon boundary.
11. **Clippy Pedantic (Rue, 2026-12-13):** `pedantic` on top of `all`; CI fails on any warning (including rustdoc warnings under `--document-private-items`). Noisy pedantic lints are allowed in `[workspace.lints.clippy]` in `Cargo.toml`, each with its reason; add none without Rue's decision. A single-site exception uses `#[expect(clippy::<lint>, reason = "...")]` on the smallest item, never a bare `allow`. `nursery` and `restriction` stay off.
12. **No Merges, Force-Pushes or Settings Changes Without Approval (Rue, 2026-12-16):** Without Rue's explicit approval in the current turn, never merge a PR (including enabling auto-merge or adding it to the merge queue), force-push or otherwise rewrite a remote branch, or change repository settings, rulesets, or SSH or auth keys. Agents open and verify PRs; Rue merges them.

## Working Style

- **Answers:** Bottom line first, no preamble, self-contained (a link alone is not an answer). Ask for missing context (repro, environment, constraints) instead of guessing; ask about the underlying goal when a request looks like an XY problem.
- **Calibrate Effort to the Cost of Being Wrong:** Hard-to-reverse decisions (architecture, crate boundaries, public APIs, wire protocols, on-disk formats, new dependencies) get in-depth analysis, trade-offs and the evidence that would change the conclusion; propose them with a recommendation and **wait for Rue's decision**, never proceed by default. Cheap-to-reverse changes (local refactors, naming, tests) are done directly. When work is intentionally partial, say what was left out and why that is enough for now.
- **Decision Log:** Record each harness-local architectural decision Rue makes as one short file in `docs/decisions/` (see its `README.md`). Read it and the referenced Ruvi ADRs before proposing changes to an area they cover; reopen a decision only with new facts, naming them.
- **Milestone README & Demo GIF (Rue, 2026-12-14):** Before closing each major milestone (`v0`, `v1`, …), update `README.md` and re-record `docs/demo.gif` from a real run so they show every shipped capability, architecture status, commands, configuration, security model and verification steps.

## Debugging

Before proposing a fix: list the plausible hypotheses; name the check that confirms or rules out each; run the checks and fix the confirmed cause; add a regression test.

## Tests

Writing tests may be delegated, but every test states what it verifies and why. Summarize coverage in the PR description.

## Pull Requests

All work goes through PRs. Every commit and tag is signed (never `--no-gpg-sign` or `-c commit.gpgsign=false`; if `ssh-agent` is unavailable and the key needs a passphrase, request it securely or ask Rue). Hand Rue a PR link only when it is ready to approve: every job in `.github/workflows/ci.yml` passes (`ci-success` green) and nothing is left to fix.

**PR Queue Policy (Rue, 2026-12-14):** Rue's open PRs go through a GitHub merge queue:

- **Independent PRs** target `main` and use the native Merge Queue (`merge_group` in `ci.yml`), with auto-merge when supported, both only on Rue's approval (rule 12).
- **Dependent PRs** stack on the prerequisite PR's branch (`main ← PR #1 ← PR #2`) and list the stack order in each description; when a base merges, GitHub retargets the next layer to `main`.

Local checks:

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`
- `cargo test -p collective --locked`
