# Red→Green test proofs and rule-gate badges (Wave 1.2)

- Status: **implemented** (Q1–Q5 decided 2026-12-21 in §7).
- Task: `TASKS.md` Wave 1.2, "Attach deterministic Red→Green test proofs and
  repository rule-gate badges to `review/propose`".
- Builds on: `docs/walkthrough-design.md` (review pipeline and `ui/flow`
  walkthrough), `docs/verification-design.md` (Zone C runs, fingerprints),
  `docs/command-shims-design.md` (`shell_cargo` policy), Ruvi ADR 0031
  (review code and map views).

Where one option is clearly the safest it is taken and marked **Safest**,
with what was rejected ("always the safest"). Choices that
do not differ in security are left to the maintainer in §7.

## 1. Goal

When an agent's turn goes to review, the reviewer sees, without spending a
token, two facts the agent cannot fake:

1. **Red→Green proof:** each test the turn added or changed **fails on the
   code before the turn and passes on the code after it**. A test that
   already passes on the old code proves nothing about the change, and the
   reviewer should know.
2. **Rule-gate badges:** whether the head tree passes each deterministic
   gate (format, lints, tests), shown as pass/fail per gate.

Both are run by the daemon, never reported by the agent. An agent that
writes "tests pass" in its summary changes nothing here.

## 2. What exists

| Piece | Where | Used for |
| :--- | :--- | :--- |
| `review/prepare` | `ruvi-harnessd/src/supervisor_review.rs` | base and head trees of the turn, changed files |
| Walkthrough flow | `ruvi-harnessd/src/walkthrough/` | `ui/flow/open` nodes, cohorts (Tests & Docs cohort), `kind`, `tags`, filters |
| `shell_cargo` policy | `agent_shell_cargo.rs`, Zone C | `cargo test --offline`, compacted output, handle to full text |
| `verify` fingerprint | `collective/src/verify/` | cache key for a tree |
| Symbol graph diff | `collective/src/cartography/` | added and changed `fn`s under a `tests` qualname segment |

What is missing: a way to run tests against the **base** code, a list of
gates, and a place in the review to show the results.

## 3. Which tests get a proof

Tests the turn **added or changed**, found from the symbol graph diff that
`review/prepare` already builds: `fn` symbols whose qualname has a `tests`
segment or whose file is under `tests/` or ends in `_tests.rs` (the same rule
as the Tests & Docs cohort). Each is run by exact name
(`cargo test -p <package> -- --exact <path::name>`).

The index has no attributes, so a helper `fn` inside a test module is also
listed. Running it by exact name finds no test, which is reported as
"not a test" and dropped, not counted as a failure.

## 4. How Red is proven

Red needs the **new tests on the old code**. The head tree is base plus the
turn's changes, so the daemon builds a third tree:

`red tree = base tree + the head version of every changed test-only file`

A test-only file is one whose every changed symbol is a test (the §3 rule).
Source files are left at base.

Outcomes per test:

| Result on red tree | Result on head tree | Badge |
| :--- | :--- | :--- |
| fails at runtime | passes | **Red→Green** (proof) |
| does not compile | passes | **Red→Green (compile)**, weaker: the test only proves the API is new (Q4) |
| passes | passes | **No proof**: the test does not catch the change |
| any | fails | **Failing**: the change breaks its own test |
| test lives in a changed source file | — | **Not provable** without splitting the file (Q3) |

**Safest: a separate scratch worktree for the red tree, never the agent's.**
The daemon writes the red tree to a new hardened worktree (same rules as
agent worktrees, ADR 0008), runs `cargo test` there in its own Zone C, and
reuses it at the next review so cargo builds incrementally. The red and head
copies and their build directories go when the agent's worktree is removed;
`worktree/remove` and `worktree/pruneFinished` also sweep copies left
earlier, skipping agents whose proofs are running. Rejected: checking out base files inside the agent's
worktree, which would race with the agent and could leave old code behind on
a crash.

**Safest: the same execution path as today.** Tests run through the
`shell_cargo` policy in Zone C (offline, no secrets, canary tokens, time
limit, process-tree kill). Proofs add no new kind of execution. Test output is
untrusted text (the agent wrote the tests): compacted, capped, never used to
build a command line.

**Cache:** keyed by `(red tree id, head tree id, test name)`, kept like the
`verify` cache, so re-opening a review runs nothing.

## 5. Rule gates

A gate is one deterministic command on the head tree with a pass/fail result.

**Safest: gates never come from the repository.** A repository could list a
command that does anything; Zone C limits the damage but the user never
chose it. Rejected: reading gates from `AGENTS.md`, `.ruvi/` or any file in
the worktree.

Built-in gates for Rust repositories (Q5 a, decided 2026-12-21):

| Gate | Command (Zone C, `--offline`) |
| :--- | :--- |
| format | `cargo fmt --all --check` |
| lints | `cargo clippy --workspace --all-targets -- -D warnings` |
| tests | `cargo test --workspace` |

Rules that need judgment (naming, design) stay with the reviewer; this
document does not try to check `AGENTS.md` prose.

## 6. Where the results show

The review already opens a walkthrough flow (`ui/flow/open`) after
`review/propose`. Two ways to show the results (Q1):

- **a. Flow nodes (no Ruvi change).** One `tip` node per proven test
  (`kind: risk` for No proof and Failing), plus one node with the gate
  badges, all tagged `proofs` for a "Proofs" filter. No edges: the test's
  own node may be collapsed into its file or directory (64-node budget).
  Works with today's Plugin API.
- **b. New `proofs` and `gates` fields on `review/propose`.** Ruvi draws them
  in the review tab header. Needs a Ruvi ADR, a Plugin API change and Ruvi
  code; nicer to read, and visible in code view without the map.

## 7. Decisions

| # | Question | Options | Recommendation |
| :- | :--- | :--- | :--- |
| Q1 | Where do proofs and badges show? | a. flow nodes (works today) · b. new `review/propose` fields (Ruvi ADR first) | **a**, and move to b later if the map is not enough |
| Q2 | When do they run? | a. automatically on every `review/prepare` · b. only when the reviewer asks (a key on the review) | **a**: the reviewer sees them without asking; costs build time, no tokens, and the cache avoids reruns. The agent can already run the same tests in the same Zone C |
| Q3 | Tests inside a changed source file (`mod tests` next to the code) | a. "Not provable", shown as such · b. splice the test module into the base file | **a**: b is fragile; this repo already keeps tests in `_tests.rs` files |
| Q4 | Does a test that does not compile on the old code count as Red? | a. yes, as a weaker "Red→Green (compile)" badge · b. no, "No proof" | **a**: it is true that the test needs the change, and the badge says how |
| Q5 | Which gates? | a. the three built-in gates above · b. a list in `config.toml` (trusted config, needs an ADR) | **a** now (KISS/YAGNI); b when a second language needs other commands |

**Decided (2026-12-21):** Q1 a (flow nodes in the review map), Q2 a (runs on every `review/prepare`), Q3 a ("Not provable"), Q4 a (counts, with its own weaker badge), Q5 a (three fixed built-in Rust gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`; never from repository files and without expanding `config.toml` now).

**Shown as (2026-12-23):** each proof merges into its test's own node.
Full proofs sit in a `Tests` map group, build-only proofs in a separate
`Tests (build only)` group, so the weaker proof never counts as a full one.
Ruvi counts each group's nodes that are not a risk (`ui/flow` `groups`).
No proof, Failing, Not provable and unfinished tests are risks, so the
count is never higher than the truth.

Security does not differ between the options of any question: every option
runs the same commands in the same Zone C, and none takes a command from the
repository.
