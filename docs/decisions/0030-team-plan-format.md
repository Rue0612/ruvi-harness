# 0030. The format of a team's plan

Accepted, 2026-12-26. Details section 3 of [the Collective's design](../collective-design.md). An example: [`example.toml`](../../crates/collective/src/plan/example.toml).

**Decision:**
- **A plan is TOML,** with one `goal`, up to 10 `conventions`, and a table for each `[[contract]]` and `[[task]]`. A task is what the design calls a piece: "task" is the word on the screen.
- **A task** has an `id`, a `goal`, what it `owns`, the contracts it `provides` and `needs`, and one `test`: a new file that no task owns, with its whole code.
- **A task owns whole files or single symbols:** `src/a.rs` or `src/a.rs::Store::save`. Owning a type also takes its methods.
- **`size` and `after` are new.** `size` is small, medium or large. `after` lists the tasks that must be done first. Needing a contract does not make a task wait, since it starts from the signature.
- **The harness refuses** code with two owners that may run at the same time ([decision 0052](./0052-one-file-after-the-other.md)), circular waits, a contract without exactly one provider or without a user, a task with no test, and any field it doesn't know. It tells every problem at once.
- **Names are ASCII,** and each place in the code has one spelling. Goals, conventions and test code are free text, shown with their invisible characters.
- **A team has to be at least 1.5 times as fast as one agent,** counting the sizes. If not, the harness says one agent is enough. The 1.5 is a first guess, to adjust after the benchmark.

**Why:** you read and approve the plan, and may edit it, so it has to read well. TOML shows the test's code as it is, and `config.toml` already uses it.

**Rejected:**
- JSON: code becomes one long line full of `\n`.
- Only whole files: two tasks in one file could never run at the same time.
- Estimates in minutes or tokens: models predict their own work badly.

**Limits:** `size` is the planner's word. Whether a named symbol exists, and whether a signature is valid Rust, is not checked here.
