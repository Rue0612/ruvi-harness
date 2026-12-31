# 0128. One tab for the project

Accepted, 2026-12-31. Builds on [0119](./0119-one-list-of-tasks.md) and Ruvi's [0116](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0116-one-flow-seen-three-ways.md). Replaces the tab of [0113](./0113-the-plan-as-map-and-board.md) and the cards without teams of [0023](./0023-map-of-agents.md).

**Decision:** `:Harness project` opens one tab in place of `:Harness map` and `:Harness plan`. `Tab` goes to the next of its three views:
- **Teams:** the project among its teams, agents and tasks, as in [0039](./0039-the-map-of-teams.md). A task is on the map of its team. The tasks of no team, and the done ones, are on a map of their own, behind the card `Other tasks`.
- **Board:** a column for each status.
- **Timeline:** `Now`, what someone works on or what needs you, and `After`, the rest. Done work leaves it.

**One piece of work is one card.** A task that an agent or a goal works on is the card of that agent or goal, with the task's number. A goal is one piece of work on the board, whatever its pieces.

**Work that is not in the plan is marked `NEW`,** once there is a plan. Showing it writes nothing: only you put work in the plan.

**The plan is read when the tab opens and each time the harness writes it.** `agent/list` says how many times that was, so an idle tab still costs nothing. When it can't be read, the first line says why and the agents show all the same.

**Why:** two tabs showed two halves of the same work, and neither said which task an agent was on.

**Limits:**
- 512 cards for all of it, like Ruvi's. When a plan has more, done tasks go first, and the first line counts what is missing.
- The board and the timeline have only the work of this Ruvi's project.
- An agent that ended its turn stays in `Working` until its task is done: only you say that.
- A plan changed by hand, in its file, shows when the tab opens again.
- `stage` of a task, such as a version, is not shown yet. It will be a folder of the timeline.

**Rejected:**
- Keeping `map` and `plan` as other names: nobody but us uses them yet, and two names for one tab need explaining.
- All the tasks around the project: with a real plan, the agents were lost among them.
- A card for the task and another for its agent: the same work would be on the board twice.
