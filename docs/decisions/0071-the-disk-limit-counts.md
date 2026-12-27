# 0071. The disk limit counts

Accepted, 2026-12-27. Builds what Ruvi's decision 0008 planned.

**Decision:** before the harness makes a worktree for an agent, it measures what the worktrees and the builds of all agents take, in all projects. At `max_disk_bytes` or more:
1. The finished worktrees of that project go, as in [0070](./0070-finished-worktrees-are-cleaned.md), the one used longest ago first, until there is room.
2. If that is not enough, the agent does not start, and the message says how much is used and what to do. A team pauses with the same message.

Nothing else is ever removed. Agents that already have a worktree go on, and so do their commands. The default stays 10 GiB: when agents do not fit, their builds should shrink, not the limit grow.

**Why:** the limit was in the settings, but nothing measured the disk.

**Rejected:**
- Also refuse the commands of agents that run: they could not finish, so their work could never be reviewed and cleaned.
- Measure in the background and use the last figure: it may be old, and measuring takes under a second.

**Limits:**
- Each project measures its own files and reads what the others wrote down ([0081](./0081-one-service-for-each-project.md)).
- An agent that already runs can go above the limit.
- Finished worktrees of other projects count, but only go when an agent starts there.
- An agent that builds and tests all of Ruvi takes about 1.8 GB ([0072](./0072-small-builds.md)), so about five fit at once. A larger project fits fewer.
