# 0141. The daemon's Git ends in time

Accepted, 2026-12-31. Adds to [0080](./0080-git-writes-only-its-data.md), which made every Git call safe to stop at any moment.

**Decision:** a Git that the daemon runs itself is stopped when it did nothing for 5 minutes, or after an hour whatever it does (`git_run.rs`).
- **Doing something** means that the processor time, reads or writes of Git, or of a program it started, changed. The daemon looks every 30 seconds, in `/proc`.
- **It is asked to stop first,** with everything it started, and has 5 seconds to remove its locks. Then it is killed. One that still ends well counts as done.
- **A stopped Git has not answered.** Where the exit status is the answer, such as whether a branch exists or which ignore rules hold, it is an error and not a no. The project is not called "not a Git repository" for it either, and it is not tried again by itself.

**Why:** Git waits for ever for some things that a project or an agent can leave in its way. The request then never ended, and neither did what waited for it.

**The numbers:** measured with 100,000 files (1.4 GB), nothing in memory. On the slow disk, limited to 100 reads a second and 60 MB/s, a tenth of the files was measured and the time multiplied by ten.

| | Fast disk | Slow disk |
| --- | --- | --- |
| Read every file for a commit | 10 s | 24 min |
| Pack where an agent starts | 4 s | 9 min |
| Look for changes | 1 s | 8 min |
| Make a worktree | 8 s | 2 min |

An hour is more than twice the slowest. With 10 reads a second, looking for changes went at most 6 seconds without a sign that Git works.

**Rejected:**
- Only a limit on the whole time: long enough for a large project, it is far too long to wait for a Git that is stuck.
- A short limit for some commands and a long one for others: a list to keep right, and a mistake in it stops honest work.
- Kill at once: the lock that Git leaves then stops every later Git there, until the daemon starts again.

**Limits:**
- A Git that a disk holds so that it can't even be killed is still waited for.
- One that is killed after the 5 seconds can leave a lock. As after any kill, that goes the next time the daemon starts.
- Where the system has no `/proc`, only the hour counts.
- Each call has its own limit. A request that makes several can take longer.
