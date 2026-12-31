# 0099. What you do with one agent of a team

Accepted, 2026-12-29. Completes [0032](./0032-permanent-teams-and-stuck-agents.md) and [0098](./0098-what-you-decide-about-a-stuck-task.md).

**Decision:**
- **The card of an agent at work can pause it, stop it, or give its task to a new one.** Until now you could only do that to the whole goal.
- **Pausing lets the turn end first,** as with a goal. The other agents go on. The agent keeps its memory and files, and the same key goes on with it.
- **A pause belongs to the task.** If the agent closes while it is paused, no other opens before you go on. An agent that you put on the task yourself is never paused.
- **Stopping ends the agent now, after a question.** Its task is stuck, so you decide about it as in 0098.
- **Giving the task to a new agent does both at once.** The new one starts from the plan, in a worktree of its own.
- **You can write to all the agents of a goal.** Those at work read it before their next turn, and one that waits for others opens again to read it. Later ones read it with their task. Agents whose work waits for your review don't get it.
- **What you write to all has a limit of 8000 characters for each goal,** since every new agent reads all of it.
- **Only you do this.** The calls go through the daemon's socket, which no agent has. Pausing, stopping and replacing name the agent you saw on the card, and are refused when the task has another one by now. Going on names only the task, since the pause is the task's.

**Why:**
- One agent on the wrong way is no reason to stop the others.
- Telling each agent the same thing takes a chat for each, and the ones that open later would never hear it.

**Rejected:**
- Cut the turn when you pause: what it spent would be lost. `Stop` does that.
- Put your text into a turn that runs: a message waits for the turn to end ([0027](./0027-messages-wait-for-the-turn.md)).
- Send it to agents that are done too: they would change work that you are reviewing. Its review takes your answers.

**Limits:** A paused agent keeps its place in `max_global_agents`, as one of a paused goal does.
