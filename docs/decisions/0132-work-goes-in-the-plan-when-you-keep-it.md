# 0132. Work goes in the plan when you keep it

Accepted, 2026-12-31. Builds on [0119](./0119-one-list-of-tasks.md) and [0128](./0128-one-tab-for-the-project.md).

**Decision:** on a card of the project's tab that an agent or a goal works on, `K` (`keep_task`) opens a window to choose its task:
- **`New task`**, on `NEW` work: adds a task with the name on the card, and the team of the goal when it has only one.
- **A task that nobody works on** and is not done: the work becomes that task.
- **`No task`**, on work that has one: the card is `NEW` again. The task stays in the plan, with nobody on it.

Nothing is written before you choose. Agents have no tool for it.

**Why:** most work starts in a chat, not in the plan. One key puts it there, and one window answers both "is this new?" and "is this that task?".

**Limits:**
- An agent without a message has no name for a new task, so it can only take one that exists.
- The new task gets no stage and needs nothing: that is edited in the plan.
- A task that left the plan while the window was open is refused, and Ruvi says so.

**Rejected:**
- Saving every piece of work by itself: the plan would fill with one-line questions to agents.
- One key for a new task and another for one that exists: the first would often add a task twice.
- Asking for the name first: the card's name is right most of the time.
