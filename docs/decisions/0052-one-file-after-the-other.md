# 0052. Two tasks of a plan may own the same code, one after the other

Accepted, 2026-12-26. Changes [decision 0030](./0030-team-plan-format.md), which refused any code with two owners.

**Decision:**
- **Two tasks may own the same code when one comes after the other,** through `after`, directly or through other tasks. The plan has no new field.
- **Needing a contract is not enough.** Such a task starts at once, from the signature.
- **The second task starts once you accept the first one,** so it has that work from the beginning.
- **It has to keep the contracts in that code.** Others may already use them. Its agent is told so, and the harness checks it after the test passes, like for the task that wrote them.
- **On the plan's page, `Only it changes` is now `Changes only`,** since another task may change the same code later.

**Why:** a busy file, such as `main.rs`, often needs a change from several tasks. They never run at once, so there is nothing to join by hand.

**Cost:** the second task waits for your review of the first. A plan with many such tasks is slow, and then the harness says that one agent is enough.

**Rejected:**
- A list of busy files, with a turn in the middle of a task: it needs a new field and a new tool for the agents.
- Keep refusing: the planner has to put both changes in one bigger task.
