# 0098. What you decide about a stuck task

Accepted, 2026-12-29. Completes [0032](./0032-permanent-teams-and-stuck-agents.md) and [0046](./0046-editing-a-plan-as-text.md).

**Decision:**
- **A task that its agents gave up on asks you what to do:** read what the last one did, change the task in the plan, try with a new agent, or leave the task out. The question says why each agent closed and what it spent.
- **Changing it opens the whole plan as text,** on the line of the task. Each `:w` sends it, with the same checks as a draft. Only that task may be another one. The goal, the rules, the contracts, the names and the other tasks stay, since agents work with them now.
- **The change starts nothing.** You start the new agent, with `t` on the card.
- **A text goes only over the plan it was opened from,** as with a draft. The harness writes it from the plan it runs, so your own comments in the first text are not there.
- **Leaving a task out takes the tasks that can't be done without it:** those that come after it or use what it writes, directly or through others. You see their names and say yes once more. Their agents end, and their work stays in their chats.
- **What you accepted always stays.** When nothing is left to do, the goal is done, or stopped if you accepted nothing.
- **Only you decide this.** `team/change_task` and `team/leave_out` go through the daemon's socket, which no agent has.

**Why:**
- Two agents that fail in the same way often have a wrong task. A third one would spend the same again.
- A task that waits for one that never comes would keep the goal open for ever.

**Rejected:**
- Change any part of a plan that runs: agents already have the old text, and their finished work was judged by it.
- Start a new agent on each `:w`: saving a file would spend tokens.
- Let the tasks after it start anyway: the plan says that they need it. You can change that in the plan.
- Bring a task back that was left out: a new goal does it.

**Limits:** A changed task stays on the map of the team it was in, also when its files are another team's now.
