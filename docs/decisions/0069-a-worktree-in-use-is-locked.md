# 0069. A worktree in use is locked

Accepted, 2026-12-27. Builds what Ruvi's decision 0008 planned.

**Decision:** nothing deletes the worktree of an agent that still needs it, not even `:harness discard`.
- **Running agent:** the harness refuses, and names `:harness stop`. It also locks the worktree in Git (`git worktree lock`, with the daemon's process number) from the agent's start to its end, so `git worktree remove` refuses too.
- **Closed agent of a team** that has a task of a goal which is not over: it waits for you, for others or for your review. The harness refuses, and names the goal to stop.
- **After a crash** the lock stays. It goes when the worktree is next used or removed, if that daemon is dead. On Linux, another program that now has its number does not count.
- A lock you made yourself stays, and also keeps the worktree.

**Why:** `:harness discard`, or `:harness remove` before the agent changed anything, deleted the files under a running agent.

**Rejected:**
- Only ask the daemon's list of agents: a `git worktree remove` in a terminal would still delete the files.
- `discard` stops the agent first: one wrong id would lose work in progress.

**Limits:** `rm -rf` on the directory, or `git worktree remove --force --force`, still delete it.
