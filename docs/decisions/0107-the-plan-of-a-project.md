# 0107. The plan of a project

Accepted, 2026-12-29. [0119](./0119-one-list-of-tasks.md) links its tasks to the agents and teams that work on them, and [0129](./0129-decisions-beside-the-plan.md) to the project's decisions.

**Decision:**
- **Each project can have a plan of its own:** tasks with a name, and optionally a number, a stage, what they need, an owner, a state and a source. In the code it is a `roadmap`, because `plan` is the work of one team ([0030](./0030-team-plan-format.md)).
- **It is one TOML file,** `<data dir>/roadmaps/<project>.toml`, which only your user can read. It is not in the repository. Only an import that you ask for ([0111](./0111-tasks-from-a-markdown-list.md)) and the list of decisions ([0129](./0129-decisions-beside-the-plan.md)) read from there.
- **`roadmap/read` and `roadmap/write`** are its only ways in, and only Ruvi can use them: no agent has a tool for it. A write sends the whole text and the one it was made from. When another window changed it meanwhile, nothing is replaced.
- **Everything is checked before it is written.** A file that was damaged by hand is named in the error and stays as it is.
- **`free` and `waits` are never written.** They follow from what each task needs.
- **The owner is always a person.** What an agent does at this moment is not in the file.
- **A task can say where it comes from:** `source = { service = "jira", id = "RUVI-12" }`. No service is connected yet. Each will be a plugin of its own, so only that plugin has the network and the account.
- **An id is for the harness, a number for people.** The harness writes the id of a new task, and a chat will keep it, so a number can change.
- **The plan stays until you change it.** It is what you wrote, not a record of what was done.

**Why:**
- The map and the board of the plan are drawn from it by code, with no model and no tokens.
- The service of the project is already the one that writes for all its open windows, and knows what its agents do.

**Rejected:**
- Using `TASKS.md` as the plan: its text is for people, and it can't say who has a task now.
- A plan in Ruvi itself: Ruvi doesn't know the agents, and would need a protocol to hear of them.
- One plugin for the plan and Jira: people without Jira would give it the network for nothing.
- Merging two texts: a merged plan is one that nobody read.

**Not here:** the screens, tasks that change with their agent, and connections to services.
