# 0143. The open Ruvis tell each other their teams and goals

Accepted, 2026-12-31. Rue chose teams and goals over teams alone. Adds to the message of [0085](./0085-open-ruvis-tell-each-other.md), whose rules all stay. [0153](./0153-a-team-of-two-projects.md) adds the other project of a team.

**Decision:** each Ruvi tells the others, besides what 0085 has:

| Of | What |
| --- | --- |
| Each team of its project | `id`, `name` |
| Each goal | `id`, `name`, `state`, how many tasks are `done`, `next` (not started) and in `total`, and the ids of its `teams` |
| Each agent | the id of its `goal` and of its `team` |
| Each thing that waits | the id of its `goal` |

- **Never told:** the names of tasks that are done or not started, the text of a plan or of a task, contracts, the project's plan, why a goal is paused, tokens and the paths of a team. An agent's first message and what it does now are told, as before, but of one in a team only the id of its task: its first message is the harness's own, with text of the plan.
- **Every agent that has a task of a team is told,** also one that ended while its task waits for you. The map of its own Ruvi has a card for it.
- **With `teams` off** there are no teams or goals in the message.
- **It stays only in memory and only told.** No service or agent hears it, and nobody can ask for or change something with it.
- **What comes in is checked as the rest is:** at most 64 teams and 64 goals, names of at most 80 characters without hidden ones, ids that the harness gives, and numbers of tasks that fit each other. An id of a goal or a team that isn't in the message is dropped. One with a state that isn't known refuses the message.
- **Of more than 64 goals,** finished ones are left out first.
- **The team of an agent is left out** when its task has none and its goal has several.
- **The message's version is 2.**

**Why:** the map of another project is then the same as in its own Ruvi. Without goals it would be another screen for the same team.

**Rejected:**
- Only teams: a team of another project would open without its goals.
- Names of the tasks as well: the map shows only how many there are, and each name more is one more thing that leaves its window.

**Limits:**
- Ruvis with different versions of the plugin don't show each other until all are opened again, as 0085 says.
