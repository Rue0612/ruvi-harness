# Ruvi Harness Agent Guidelines

Canonical project specifications live in `ARCHITECTURE.md`, `TASKS.md`, and `deny.toml`.
Cross-repository editor and harness ADRs live in [`Rue0612/ruvi/docs/decisions/`](https://github.com/Rue0612/ruvi/tree/main/docs/decisions) (especially `0005`, `0006`, `0008`, `0009`, `0010`, `0012`–`0018`); local harness decisions live in `docs/decisions/`.

## Communication & Language

- Communicate with the user (Rue) in **Portuguese**.
- Write all code, comments, identifiers, `rustdoc`, and repository documentation in **English**.

## Operational Rules

1. **Explain Before Any Permission Prompt:** Before invoking any action that triggers a user permission prompt (especially `BypassSandbox: true`, network access, `cargo fetch`, `git push`, `gh pr create`, or dependency updates/installations), explain clearly in Portuguese *what* command is needed and *why*, and wait for Rue's explicit go-ahead. Stay inside the sandbox by default.
2. **Zero Known CVEs:** Do not introduce or update dependencies with known CVEs or security advisories. Keep `[advisories] ignore = []` in `deny.toml`. Whenever adding or updating crates (after an approved fetch), verify advisories cleanly (`cargo deny check advisories`) alongside `cargo deny --offline check licenses bans sources`, and report any advisory immediately instead of ignoring it.
3. **Dependency Policy:** Add a crate only when it is clearly needed and `std` or an existing dependency cannot do the job. A new crate must be widely used or from a well-known maintainer or organization (for example BurntSushi, dtolnay, tokio-rs, rust-lang, rustls, tree-sitter), actively maintained (a release within roughly the last year), and licensed under the `deny.toml` allow list. Prefer pure Rust, and disable default features and enable only what is used. Never add a git or path dependency from outside the workspace, never use `[advisories] ignore`, and never commit a crate that `cargo deny` flags as vulnerable, unmaintained, or yanked. Justify every new dependency in the PR description. A new dependency is a hard-to-reverse decision: propose it and wait for Rue (see Calibrate Effort).
4. **Four-Crate Acyclic Boundaries & `collective` Independence (Rue, 2026-12-14):** Preserve the acyclic 4-crate dependency graph (`collective`, `ruvi-harness-sandbox` ← `ruvi-harnessd` ← `ruvi-harness`):
   - `collective` must have **zero** dependency on `ruvi`, `ruvi-harnessd`, `ruvi-harness-sandbox`, or LLM SDKs, accept a configurable `--data-dir`, and pass `cargo test -p collective --locked` standalone so it can be extracted cleanly into its own repository once `v1`/`v2` formats stabilize.
   - `ruvi-harness-sandbox` is a pure security crate with zero UI or LLM logic.
   - `ruvi-harnessd` is the user-level supervisor daemon (Zone B, Trusted Computing Base). It reads `~/.config/ruvi/config.toml` directly as trusted policy and never trusts repository-local configs for permissions or budgets.
   - `ruvi-harness` is a thin Ruvi plugin bridging Ruvi's Plugin API v1 to `ruvi-harnessd`.
5. **Architecture & Gates:** Preserve Rust 2024 edition, `#![forbid(unsafe_code)]` workspace-wide, zero telemetry (100% local by default), fail-closed OS sandboxing (never run an agent or console command unconfined by surprise), and zero impact on Ruvi's cold-start budget.
6. **Licenses (Rue, 2026-12-11):** Dependencies must be MIT or Apache-2.0 (or a permissive equivalent in the `deny.toml` allow list). No MPL, GPL, or other copyleft. CI enforces this with `cargo deny` (`[licenses] allow`, no `exceptions`).
7. **No Magic Numbers:** Every meaningful value is a named constant. A value becomes external configuration only when it genuinely varies between environments or users; otherwise prefer KISS/YAGNI over speculative configurability.
8. **No npm, Verified Tools:** `ruvi-harness` and its tooling never use npm. Install external tools only from official release binaries with verified checksums, or with `cargo install --locked`; otherwise tell the user to install via their system package manager. The harness never calls a system package manager itself.
9. **Small Files and Functions (Rue, 2026-12-13):** A `.rs` file stays at or under 500 lines and a function at or under 100 lines of code, so every file can be read and reviewed by hand. Split along natural seams (child modules, one `impl` block per concern); tests kept in their own file count on their own. When a change would push code past a limit, split it first in a move-only commit. `crates/ruvi-harness/tests/file_size_limits.rs` and the CI `file-size` job enforce the 500-line file limit, and `clippy::too_many_lines` (threshold in `clippy.toml`) enforces the 100-line function limit. Never add an `expect` or `allow` for these limits.
10. **Zero-Trust Security Invariants (Rue, 2026-12-14):** Treat every agent, driver, repository script, and console command as potentially malicious ("virus model"). Never trust `.git` files inside worktrees, never run repository git hooks or `core.fsmonitor`, never trust repo-local permission or hook overrides, validate egress hostnames with a single-parse strict ASCII parser, enforce Plan vs. Build read-only mode by omitting write tools from the active tool schema, and keep `0700` Unix socket + `SO_PEERCRED` verification as the default local daemon boundary.
11. **Clippy Pedantic (Rue, 2026-12-13):** The workspace follows clippy's `pedantic` group on top of `all`, and CI fails on any warning (including rustdoc warnings under `--document-private-items`). The few pedantic lints that are noise here are allowed in `[workspace.lints.clippy]` in `Cargo.toml`, each with its reason; do not allow more there without Rue's decision. When one site really needs an exception, use `#[expect(clippy::<lint>, reason = "...")]` on the smallest item, never a bare `allow`. The `nursery` and `restriction` groups stay off.

## Working Style

- **Answers:** Bottom line up front, no preamble, self-contained (a link alone is not an answer). Ask for missing context (repro, environment, constraints) instead of guessing, and ask about the underlying goal when a request looks like an XY problem.
- **Calibrate Effort to the Cost of Being Wrong:** Hard-to-reverse decisions (architecture, crate boundaries, public APIs, wire protocols, on-disk formats) get in-depth analysis, explicit trade-offs, and the evidence that would change the conclusion; propose them to Rue with trade-offs and a recommendation, then **wait for Rue's decision**; never proceed by default. This includes new dependencies. Cheap-to-reverse changes (local refactors, naming, tests) are done directly. When work is intentionally partial, say what was left out and why it is enough for now.
- **Decision Log:** Record each harness-local architectural decision Rue makes as one short file in `docs/decisions/` (context, decision, rationale, rejected alternatives, `Rue, <date>`; see `docs/decisions/README.md`). Read both `docs/decisions/` and the referenced ADRs in `Rue0612/ruvi` before proposing changes to an area they cover, and reopen a decision only with new facts, naming them.
- **Milestone README & Demo GIF Updates (Rue, 2026-12-14):** At the end of every major milestone (`v0`, `v1`, `v2`, `v3`, etc.), update `README.md` and re-record `docs/demo.gif` from a real run to accurately showcase all shipped capabilities, architecture status, commands, configuration, security model, and verification instructions before closing the milestone.

## Debugging

Before proposing a fix:

1. List the plausible hypotheses, not just the first one.
2. For each, name the check or test that would confirm or rule it out.
3. Run the checks, then fix the confirmed cause.
4. Add a regression test for the bug.

## Tests

Writing tests may be delegated, but every test must make clear what it verifies and why. Summarize what is covered in the PR description.

## Pull Requests

All work goes through pull requests. Every commit and tag must be signed (never use `--no-gpg-sign` or `-c commit.gpgsign=false`; if `ssh-agent` is unavailable and the signing key needs a passphrase, request it securely or ask Rue instead of bypassing signing). Hand Rue a PR link only when it is ready to approve: every job in `.github/workflows/ci.yml` passes (`ci-success` green) and nothing is left to fix.

**PR Queue Policy (Rue, 2026-12-14):** Organize open PRs from the same user (Rue) into a GitHub merge queue using a hybrid strategy:

- **Independent PRs** target `main` and use GitHub's native Merge Queue (wired via `merge_group` in `.github/workflows/ci.yml`) with auto-merge enabled when supported.
- **Dependent PRs** stack on top of the prerequisite open PR's branch (`main ← PR #1 ← PR #2`) and list the stack order in each PR description.

Locally, the core checks are:

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`
- `cargo test -p collective --locked`
