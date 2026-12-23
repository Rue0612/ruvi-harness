# Ruvi Harness Agent Guidelines

Read `ARCHITECTURE.md` and `docs/decisions/` before changing an area. Code cites these rule numbers: never renumber them.

## Rules

1. **Permission first.** Explain and wait for approval before leaving the sandbox, using the network or installing anything.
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
    - Plan mode leaves write tools out of the schema.
    - The daemon's socket is `0700` and checks `SO_PEERCRED`.
11. **Clippy pedantic, zero warnings.** Never use a bare `allow`.
12. **Never merge, force-push or change repository settings** without explicit approval.

## Workflow

- Security comes first. For any other design decision, recommend an option and wait. Ask one question at a time.
- Record decisions in `docs/decisions/`.
- Fix bugs by testing hypotheses, and add a regression test.
- Show a screenshot of every UI change before opening its PR. Screenshots in a PR, captions included, are always in English.
- Each milestone updates `README.md` and records `docs/demo.gif` again from a real run.
- Sign every commit. Hand over a PR only when CI is green. A PR that depends on another targets its branch.

## Checks

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`
- `cargo test -p collective --locked`
