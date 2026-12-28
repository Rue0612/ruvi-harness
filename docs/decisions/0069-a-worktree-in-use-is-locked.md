# 0069. A worktree in use is locked

Accepted, 2026-12-27. Builds what Ruvi's decision 0008 planned.

**Decision:** nothing deletes the worktree of an agent that still needs it, not even `:harness discard`.
- **Running agent:** the harness refuses, and names `:harness stop`. From the agent's start to its end, the daemon also holds the system's lock on the worktree's directory, and locks the worktree in Git (`git worktree lock`), so `git worktree remove` refuses too.
- **Closed agent of a team** that has a task of a goal which is not over: it waits for you, for others or for your review. The harness refuses, and names the goal to stop.
- **After a crash** the lock in Git stays, but the system gives its own back when the daemon's process ends. So the lock in Git goes when the worktree is next used or removed, if nobody has the system's lock. When that can't be known, the worktree stays, and no agent starts in it.
- **A lock of an older version** has the number of a process, which says nothing in a sandbox. It stays like one of yours: the agent can go on, but the worktree is only removed after `git worktree unlock <id>` in that worktree, which the error names. Only a crash of that version leaves one. If the files are gone too, the lock goes by itself.
- A lock you made yourself stays, and also keeps the worktree.

**Why:** `:harness discard`, or `:harness remove` before the agent changed anything, deleted the files under a running agent.

**Rejected:**
- Only ask the daemon's list of agents: a `git worktree remove` in a terminal would still delete the files.
- The number of the daemon's process in the lock, as it was at first: in a sandbox the number of a process outside means nothing, so an agent at work would look dead.
- A lock file beside the worktree: whoever can write there can delete it, and then the worktree looks free.
- `discard` stops the agent first: one wrong id would lose work in progress.

**Limits:** `rm -rf` on the directory, or `git worktree remove --force --force`, still delete it.
