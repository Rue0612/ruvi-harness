# 0010. A reviewer that proves what it finds

Accepted, 2026-12-23. The signals and mutation testing are built, the model part isn't. Design: [`reviewer-design.md`](../reviewer-design.md).

**Decision:** a review also looks for problems that no test covers.
- **Without a model, always on:** changed functions that no test reaches, and new use of processes, network, files or environment variables.
- **Mutation testing, on demand, without a model:** the harness breaks a function on purpose and sees whether a test notices. It's our own small version.
- **With a model, only when you ask:** one mode for every size of change. It skips code that only moved and reads the riskiest first, up to a limit. It lists what it didn't read, and goes on if you ask.
- **You pick the reviewer each time,** from the agents in your `config.toml`. There is no default. Another company's model has other blind spots, but your code also goes to that company.
- **Findings must be proven:** the reviewer writes a test and the harness runs it. What it can't prove shows as a suspicion.
- **Findings** get their own `Findings` group in the map and a comment on the line.
- **Order:** the signals first, then mutation testing, both before the Collective. The model part comes after the Collective (v2). Mutation testing moved ahead of it on 2026-12-24, to use it sooner.

**Why:** Red→Green proves that a test catches the change, not that the change has the right tests. The harness already knows most of the rest at 0 tokens. For the model, a diff is cheap: 1,000 to 20,000 tokens in the four PRs we measured. Exploring the repository is what costs.

**Security:**
- Code under review can carry instructions, so the reviewer gets only text: a new session with no worktree and no tools.
- It can't accept, reject, apply or merge. "No findings" never shows as a pass, and it can't hide a signal or a proof.
- Its tests run only in Zone C, in their own copy.

**Rejected:**
- A reviewer that explores the repository: it costs many times more and needs tools.
- The model on every review: it spends without being asked.
- Two modes, "only the risky parts" and "everything": reading the riskiest first covers both.
- `cargo-mutants`: version 27.1.0 locks crates with known advisories, three of them in `serde_json` (RUSTSEC-2026-0649, 0650 and 0659).
- One fixed reviewer in the config: the right one depends on who wrote the change.
- Findings only inside each function's node: you'd have to open them all.
- Everything now: it would delay the Collective.
