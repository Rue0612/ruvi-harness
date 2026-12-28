# 0018. Each agent has its own Git directory

Accepted, 2026-12-24. The daemon now keeps the agents' commits in a repository of its own ([0084](./0084-a-repository-of-the-harness.md)).

**Decision:** the sandbox shows an agent a small Git directory made for it, in place of the repository's.
- **It holds** the version the agent started from, the checkpoints made since, one branch and an index. No older history, other branches, remotes or hooks. From the project's Git config it takes only the settings about how files compare, such as line endings.
- **Only the daemon writes it.** It's mounted read-only, and brought up to date before each turn.
- **Commit ids are the real ones,** so they mean the same to the agent, the review and you.
- **A commit that isn't right on top of the last one,** after a merge or a rebase, starts it over from that commit. Accepted code can enter that way, without the history behind it.
- **The copies that run test proofs** get one too.
- **The daemon keeps using the repository itself.** Checkpoints, reviews, merges and `:Harness open` don't change.

**Why:** an agent needs the code as it is and its own changes. What it doesn't get, it can't leak, whatever fools it.

**Rejected:**
- The whole history of its branch: `git log` and `git blame` would show more, but old commits keep what was later deleted. This is the safest option.
- A separate clone for each agent, used by the daemon too: checkpoints and reviews would have to copy work back, and the daemon would run Git on one more repository.
- Objects borrowed from the repository instead of copied: the agent would need to read all of them.

**Cost:**
- `git log` and `git blame` start at the version the agent started from.
- `git status` may list files that `.git/info/exclude` hides from you. That file isn't copied.
- One compressed copy of that version on disk for each agent, removed when it stops. With 40,000 files (about 300 MB), 130 MB and under a second.
