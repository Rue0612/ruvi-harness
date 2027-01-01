# Ruvi Harness Agent Guidelines

Read `ARCHITECTURE.md` and `docs/decisions/` before changing an area. Code cites these rule numbers: never renumber them.

## Rules

1. **Permission first.** Explain and wait for approval before leaving the sandbox, using the network or installing anything. The only exceptions are fetching locked dependencies and pushing your own branch.
2. **No known CVEs.** Run `cargo deny check` after every dependency change.
3. **Dependencies are a last resort.** Get approval first. Only well-known, maintained crates, never from git. `[advisories] ignore` stays empty.
4. **Keep the crates apart.** The graph has no cycles, and `collective` never depends on Ruvi, on the other crates or on an LLM SDK. The daemon never links `syn`.
5. **Safe and local.** No `unsafe`, no telemetry, no effect on Ruvi's cold start.
6. **Permissive licenses only,** as listed in `deny.toml`.
7. **Clean code,** KISS and YAGNI. Every option has a `config.toml` key.
8. **No npm.** Use verified official binaries or `cargo install --locked`. The harness never calls a system package manager.
9. **Small files and functions.** Up to 500 and 100 lines.
10. **Zero trust.** Treat every agent, driver, repository and command as hostile, and fail closed:
    - Nothing runs unconfined.
    - Permissions and hooks never come from the repository. Never trust a worktree's `.git` file, or run Git hooks or `core.fsmonitor`.
    - Egress hosts pass one strict ASCII parser.
    - Plan mode refuses every write tool when it is called. The tools stay in the schema ([decision 0104](./docs/decisions/0104-plan-mode-has-the-same-tools.md)).
    - Only Ruvi lets anyone in to the daemon, and it checks `SO_PEERCRED`. The daemon's sockets for its agents are `0600` in `0700`, and each agent sees only its own.
11. **Clippy pedantic, zero warnings.** Never use a bare `allow`.
12. **Never merge, force-push or change repository settings** without explicit approval.

## Workflow

- Security comes first. For any other design decision that is hard to reverse, recommend an option and wait. When it is cheap to reverse, take your recommendation and say so. Ask one question at a time.
- Record decisions in `docs/decisions/`. Open pull requests take numbers too: look at them before you take the next one.
- Fix bugs by testing hypotheses, and add a regression test. No workarounds: fix the cause where it lives. If only a workaround is possible, say so and ask first.
- Say what a change does to a security rule, looser or stricter, before anybody merges it. A diff in `tests/sandboxes/recorded/` is one.
- The harness is generic: names, texts and rules of one AI come from its driver.
- Everything in the repository is in English.
- Show a screenshot of every UI change before opening its PR, and include those screenshots in the PR description. Screenshots in a PR, captions included, are always in English.
- When needed, record a video or a GIF for the PR, whichever costs fewer tokens, for example to show an animation.
- A PR that changes a screen updates its page in `docs/screens/` and the pictures that changed (`docs/screens/README.md`).
- Each milestone updates `README.md` and records `docs/demo.gif` again from a real run.
- Explain every PR that changes code, so that it reads as steps in Ruvi: put a `ruvi-review` block in its description, as Ruvi's [`:help pull-request-explanations`](https://github.com/Rue0612/ruvi/blob/main/crates/ruvi/docs/keys.md#explaining-a-pull-request-pull-request-explanations) says. After each push, bring it up to date, its `commit` too. A change that nobody explained still shows, as `Not explained`.
- Sign every commit. Hand over a PR only when CI is green. A PR that depends on another targets its branch.

## Checks

- `./scripts/check.sh --fast`: formatting, 500-line file-size limit, and strict Clippy. `.githooks/pre-commit` runs the same; its header says how to install a copy. If you previously enabled `core.hooksPath`, clear it first with `git config --unset core.hooksPath`.
- `./scripts/check.sh`: full CI parity. In default `--strict` mode it requires Rust 1.90, `cargo-deny`, and on Linux `bwrap` (`bubblewrap`) 0.12 or newer with unprivileged user namespace access (probed via `bwrap --unshare-all --ro-bind / / true`; on Ubuntu 24.04+, enable with `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0`). It runs the tests beside Ruvi's service, which makes the real sandboxes (`scripts/with-ruvi-service.sh`). Pass `--allow-missing-tools` to warn and exit 0 when optional local prerequisites are unavailable.
- Only Linux is checked and released for now (Ruvi decision 0080). macOS CI (`.github/workflows/macos.yml`: strict Clippy, `-D warnings`, then the tests) and the macOS jobs of `release.yml` run only by hand. Locally on macOS, run `cargo clippy --workspace --all-targets --locked -- -D warnings`.

Hooks remain strictly opt-in for human developers; per rule 10, `ruvi-harness` never enables or executes repository hooks inside agent worktrees.

Individual CI gates:

- `cargo fmt --all --check`
- 500-line Rust file-size check on all tracked `.rs` files (`git ls-files '*.rs'`, enforced by `file-size` in CI and `file_size_limits` test)
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked --document-private-items`
- Parser isolation check: `cargo tree -p ruvi-harnessd -e normal,no-proc-macro --target all --locked --prefix none` must never list `syn` or `ruvi-harness-indexer`
- `./scripts/with-ruvi-service.sh cargo test --workspace --locked`
- `cargo test -p collective --locked`
- `RUSTUP_TOOLCHAIN=1.90 cargo check --workspace --locked` (MSRV from `Cargo.toml`)
- `cargo deny --locked check licenses bans sources` and `cargo deny --locked check advisories`
- `cargo build --workspace --release --locked` and `--version`/`--help` smoke tests for `ruvi-harness`, `ruvi-harnessd`, `collective`, and `ruvi-harness-indexer`
