# 0134. A folder for each version

Accepted, 2026-12-31. Builds on [0128](./0128-one-tab-for-the-project.md) and Ruvi's [0117](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0117-folders-over-the-timeline.md).

**Decision:** the timeline shows the work of one version at a time, with a folder for each over it. A version is the `stage` of its tasks. The folders are in the order that the plan names them, and `Other` at the end has the rest: tasks without a `stage`, and `NEW` work. A plan without any `stage` has no folders.

A folder says how many of its tasks are done, then `✓ done`, what is happening now (`▲` needs you, `●` working) or `not yet`. An agent or a goal counts with its own state, not with that of its task. A finished version lists its tasks.

**The project's decisions have a folder too,** the last one, with no line to the versions: the newest first, each with the versions of the tasks that follow it. `<CR>` opens its file. The card of a task with an `adr` says its number, also when no file has it.

**The list of decisions is read** ([0129](./0129-decisions-beside-the-plan.md)) with the plan: when the tab opens, and when the plan changes. Without tasks it is not read. When it can't be, the first line says why and the timeline shows all the same.

**Why:** the timeline of a whole plan is long. What you want to know is how far this version is, and what is left for it.

**Limits:**
- Ruvi takes 32 folders, so tasks of later versions than the first 30 are in `Other`.
- The folders count as cards. When there isn't room for all, done tasks go first, and the folder counts them all the same.
- Decisions take the room that is left, the newest first, and their folder says how many show.
- A decision written while the tab is open shows with the next change of the plan, or when the tab opens again.
- Inside a team, the folders still count the whole project.
