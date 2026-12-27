# 0081. One service for each project, and what they share

Accepted, 2026-12-27. Changes where [0042](./0042-choosing-the-ai-model.md), [0057](./0057-spending-limits-are-changed-in-the-harness.md) and [0058](./0058-a-login-only-for-the-agents.md) keep their files, and how [0071](./0071-the-disk-limit-counts.md) measures. [0074](./0074-one-daemon-that-ends-cleanly.md) still holds for each data directory.

**Decision:**
- **Ruvi starts a daemon for each project,** each in a sandbox of its own that sees one project. It names three paths in the environment: `RUVI_SERVICE_DATA` (the project's folder), `RUVI_SERVICE_SHARED` (one folder for all projects) and `RUVI_SERVICE_CONFIG`. If one is missing or not absolute, the daemon doesn't start: one that guessed would count the limits alone. The flags `--data-dir`, `--shared-dir` and `--config` go first. By hand, with only `--data-dir`, that folder is for both.
- **Shared:** the limits, what was spent today, the chosen models, the last agent, the places for agents and commands, how much disk each project takes, and the agents' login. **Everything else is the project's:** chats, teams, worktrees, builds, and the sandboxes of a sign-in.
- **Every limit counts for all projects together.** A daemon reads the shared files each time it needs them. It changes one only with the system's lock on `lock`, and writes it whole.
- **What an agent spent is added to the file at once.** If that fails it still counts in that daemon, which tries again. Until it works, no agent and no turn starts there, because the others can't hear of it. A daemon never goes below what it saw itself, also when the file is deleted. The first use of a new day clears the count for everybody.
- **A place for an agent or a command is a file that its daemon locks.** The system gives the lock back when the process ends, however it ends, so a crash leaves no place taken.
- **Nothing starts when nobody can know.** If the lock is held for 5 seconds, or the count, a place or what another project takes on the disk can't be read, no new agent or command starts, and the message says why. The same goes for limits that were never read. It names a damaged file, which only you delete. No worktree is removed for it, nor when the other projects alone are above the disk limit. A team tries again after 30 seconds when only the lock was held.
- **What is only shown never waits.** It is the last figure known.
- **Disk:** no daemon sees another project's files. Each measures its own at its start, every minute while agents are open or a review builds, before a new worktree, after a removal and at its end, and writes the figure down. The limit is for the sum.
- **A team waits for a place that another project has,** also with every Ruvi closed: that project's daemon ends and gives it back, and nothing else would start this one again. A project that has a place itself doesn't wait then, or two could wait for each other forever.
- **One login, used by one at a time.** Only one daemon at a time runs a step that may renew it. While you sign in to an agent in one window, another window can't start the same sign-in and says so.
- **The question about an AI's plan that ran out ([0075](./0075-a-plan-that-ran-out-asks-once.md)) comes once in each project.** A yes to pay in one never counts in another.
- **`-32010`** answers a request that found no place, or the lock held for too long. Nothing was done, and it may work in a moment.
- **Nothing old is moved or deleted.** Data from before this decision stays where it is, and no service reads it.

**Why:** the sandbox of a service shows it one project, so an agent that broke out of its own sandbox still wouldn't reach the others. But a limit that each service counts alone is no limit.

**Rejected:**
- One more process that keeps the counts: it could crash, need an update or answer a wrong client. The system's lock does none of that.
- A number of agents at work in a file: a crash would leave it wrong forever.
- A part of each limit for each project: one project could stop with most of the budget unused.
- A watch on the shared files: they are small, and reading them when needed is enough. A team that waits for a place looks again every 30 seconds.

**Limits:**
- Two agents that start at the same moment in two projects can both find room on the disk.
- What was spent and couldn't be written is lost if the daemon ends before the disk has room again. That is at most the turns that ran when it filled up.
- The limits stop agents that run away, not a hostile service. Every service, and Ruvi's side of the plugin, can write in the shared folder, so they could delete a file there or change a count. What an agent runs never sees that folder, except the login, read-only.
- A process that was stopped while it has the lock keeps the others waiting 5 seconds each time, and no agent starts until it goes on or ends.
- Agents that already run can go above the disk limit, as in 0071. The figure of another project can be a minute old.
- The figure of a project whose folder you deleted by hand still counts, until its file in `disk` is deleted.
- A daemon started by hand on a folder of its own counts alone.
