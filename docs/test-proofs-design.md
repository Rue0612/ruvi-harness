# Red→Green test proofs design

Accepted, 2026-12-21, and built. Code cites the section numbers.

## 1. Goal

The reviewer sees two facts that an agent can't fake, at 0 tokens:
- **Red→Green:** each new or changed test fails on the old code and passes on the new code.
- **Gates:** whether format, lints and tests pass.

The daemon runs them. What an agent says about tests counts for nothing.

## 2. Reuses

The review's trees and changed files, the symbol diff, the `shell_cargo` rules and Zone C.

## 3. Which tests

Every new or changed `fn` with `tests` in its name path, or in a file under `tests/` or ending in `_tests.rs`. Each runs by exact name. A name that finds no test is a helper function, and is dropped. A test that only moved is left out too: it passes on both sides.

## 4. How it's proven

`new code = a copy of your files as they are now, with the agent's work joined in` ([decision 0029](./decisions/0029-proofs-on-your-files.md))

`red tree = the same copy without that work + the new version of each changed file that has only tests`

| On the red tree | On the new code | Badge |
|---|---|---|
| Fails | Passes | **Red→Green** |
| Doesn't compile | Passes | **Red→Green (build)**, weaker: it only proves the test needs the new code |
| Passes | Passes | **No proof** |
| Any | Fails | **Failing** |
| The test is in a changed source file, outside a crate's `src` and `tests`, or in a module the old code can't build | | **Not provable** |
| A crate isn't downloaded, so Cargo builds nothing | | **Not provable**, and says to run `cargo fetch` |
| Stopped by the time limit | | **Unfinished** |

- It runs in its own worktrees and build directories, never the agent's. An agent could plant a test binary there.
- The copy of your files is erased when the run ends. So is what it built ([decision 0072](./decisions/0072-the-harness-builds-small.md)).
- If a file can't be joined with yours, nothing runs, and one risk node lists the files and why.
- Tests run in Zone C: offline, with no API key or login, the values of `.env` and `.envrc` hidden, and a time limit. Their output is untrusted.

**Rejected:**
- The agent's worktree: it would race with the agent, and a crash could leave old code there.
- Cut `mod tests` out of a source file: fragile.

## 5. Gates

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`

A gate that fails runs again without the agent's work. If it fails there too, it says "failed, and it also fails without this change". A gate that Cargo can't build because a crate isn't downloaded did not run, and says so.

They are fixed. **They never come from the repository,** which could run anything. A list in `config.toml` can come with a second language.

## 6. Where it shows

In the review's map, all tagged `proofs`. They run by themselves when a review opens.
- **Tests:** the proof is on the test's own node, in the `Tests` group. The weaker proofs have their own group, `Tests (build only)`, so they never count as full ones.
- **Gates:** one node.
- **Risks:** No proof, Failing, Not provable, Unfinished and a gate that didn't pass. The group's count leaves risky tests out.
- **Problems:** what kept the proofs from running, each reason once, with hidden characters shown. `r` runs them again, on the map and beside the code.

**Rejected for now:** new `proofs` and `gates` fields in `review/propose`. They need a Ruvi decision.

## 7. When it runs again, and when it stops

([decision 0121](./decisions/0121-a-review-is-tested-only-for-someone.md))

- **Again:** each time your files or the accepted code change, the open reviews are joined and tested again. An out of date result is never shown.
- **Stop:** the plugin names each run and stops it with `review/proofs_stop`, which kills its commands. With `unless`, the daemon first joins the review with the files as they are now, in a copy of its own (`look`), and stops the run only if the trees differ. A stop that comes before its run counts too.
- **No Ruvi left:** when the last open Ruvi of the project closes, the daemon stops every run of its reviews by itself: the tests, "test the tests" and the tests of problems found. It sees that on the connection that each open Ruvi keeps (`daemon/attach`). The next Ruvi that opens the review tests it again.
- **The same files:** when everything passed, the daemon keeps the answer in memory, for that agent's directory, the review's two commits and the two joined trees. Only its own runs put anything there. A stopped, failed or unfinished run is not kept.
