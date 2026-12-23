# Red→Green test proofs design

Decided, 2026-12-21. The daemon side is built (`review/proofs`), the plugin doesn't show it yet. Code cites the section numbers.

## 1. Goal

The reviewer sees two facts that an agent can't fake, at 0 tokens:
- **Red→Green:** each new or changed test fails on the old code and passes on the new code.
- **Gates:** whether format, lints and tests pass.

The daemon runs them. What an agent says about tests counts for nothing.

## 2. Reuses

The review's trees and changed files, the symbol diff, the `shell_cargo` rules and Zone C.

## 3. Which tests

Every new or changed `fn` with `tests` in its name path, or in a file under `tests/` or ending in `_tests.rs`. Each runs by exact name. A name that finds no test is a helper function, and is dropped.

## 4. How it's proven

`red tree = old code + the new version of each changed file that has only tests`

| On the red tree | On the new code | Badge |
|---|---|---|
| Fails | Passes | **Red→Green** |
| Doesn't compile | Passes | **Red→Green (compile)**, weaker: it only proves the test needs the new code |
| Passes | Passes | **No proof** |
| Any | Fails | **Failing** |
| The test is in a changed source file | | **Not provable** |
| Stopped by the time limit | | **Unfinished** |

- It runs in its own worktrees and build directories, never the agent's. An agent could plant a test binary there.
- Tests run in Zone C: offline, no secrets, with a time limit. Their output is untrusted.

**Rejected:**
- The agent's worktree: it would race with the agent, and a crash could leave old code there.
- Cut `mod tests` out of a source file: fragile.

## 5. Gates

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`

They are fixed. **They never come from the repository,** which could run anything. A list in `config.toml` can come with a second language.

## 6. Where it shows

In the review's map: one node per test, in red for No proof and Failing, and one for the gates, all tagged `proofs`. They run by themselves when a review opens.

**Rejected for now:** new `proofs` and `gates` fields in `review/propose`. They need a Ruvi decision.
