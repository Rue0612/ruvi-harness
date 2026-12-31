# 0113. The plan as a map and a board

Accepted, 2026-12-29. Its tab is replaced by [0128](./0128-one-tab-for-the-project.md); the copy of `TASKS.md` stays.

**Decision:** `:Harness plan` shows the plan of the project ([0107](./0107-the-plan-of-a-project.md)) in a tab.
- **One set of cards, seen in two ways:** a map with a card for each stage, which opens its tasks, and a board with a column for each status. Ruvi draws both and goes between them with `m` and `b` (Ruvi decision 0107). An older Ruvi shows only the map.
- **On the map of a stage, a task goes to the right of the ones it needs there.** Ruvi finds a place for the others.
- **The plan's card offers the tasks of `TASKS.md`** ([0111](./0111-tasks-from-a-markdown-list.md)). A question says how many go to each stage, and nothing is added without your yes.
- **It is read when you open it or go to it,** not all the time.

**Why:** a map shows what waits for what, and a board shows what can start now. Code draws both from the file, so they cost no tokens.

**Limits:** the same as Ruvi's, 512 cards. The rest are counted on the first line. After 63 stages, tasks go to one called "Other stages".

**Rejected:**
- The tasks on the map of the agents: it is about who works now, and most tasks have nobody.
- Naming each task in the question: Ruvi has you read a question to its end, and a list can have hundreds.
- Letting Ruvi place every task: the links of a long chain crossed each other.

**Not here:** changing a task, and the agent that works on it.
