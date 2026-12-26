# 0029. Proofs run on a copy of your files

Accepted, 2026-12-26

**Decision:** a review's tests and checks run on your project as it is now, with the agent's work joined in. The harness keeps no list or copy of what you accepted.
- **Your files:** what is on disk, committed or not, without what Git ignores. An open file that holds accepted code you have not saved counts with the text in the editor. Your other unsaved edits stay out.
- **The copy is thrown away.** It lives in a repository of its own in the daemon's private directory, reads your repository's objects and never writes to it. It's erased when the run ends, or at the next run after a crash. Only the build directories stay, until the agent's worktree is removed.
- **Joining** is that of [`collective-design.md`](../collective-design.md) §8. If a file can't be joined, nothing is tested, and the map says which file and why.
- **A check that fails runs again without the agent's work.** If it fails there too, the map says so.

**Why:** your files already are the accepted version. Accepting writes to them, and undoing, committing, changing branches or editing by hand keeps them right. A second record would have to follow each of those, and be wrong whenever it missed one. It would also be one more history to keep private.

**Cost:**
- Code you left half-written can make a check fail. The second run shows that the agent isn't to blame.
- A failing check takes up to twice the time.
- The agent's tests can read files you have not committed. They run offline, and what they print never goes back to the agent. Files that Git ignores, such as most `.env` files, are never in the copy.
- A large file that Git doesn't ignore is copied in each run.
- After Ruvi restarts, accepted code that you never saved doesn't count.

**Rejected:**
- A branch or hidden Git reference with each accepted change: it drifts when you undo, rebase or change branches, and leaves your unfinished code in the repository.
- A list of accepted changes in the daemon: the same drift, and a history on disk.
- Test on your last commit only: it misses accepted work until you commit, which is when two agents break each other.
- Run in your own folder: tests could change your files, and your builds and the harness's would wait for each other.
