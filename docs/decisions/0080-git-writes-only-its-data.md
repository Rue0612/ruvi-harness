# 0080. The daemon's Git writes only Git's data

Accepted, 2026-12-27. Prepares the daemon to run in a sandbox of Ruvi's. Changes how [0018](./0018-git-directory-per-agent.md) packs and how [0070](./0070-finished-worktrees-are-cleaned.md) removes.

**Decision:** in the project's `.git`, the daemon writes only in `objects`, `refs`, `logs`, `worktrees` and `reftable`. These are the directories Ruvi's `git-write` opens. It works when each is a mount of its own, and when it can't see the user's other files.
- **An agent's pack** is made in the agent's own Git directory from its first byte. Git reads the project's objects and writes none there. Nothing passes through the daemon.
- **The daemon never runs `git worktree prune`.** In a sandbox, your worktrees in other folders look gone, and it would delete their records. Only the record of the worktree being made or removed goes.
- **An agent kept under another data directory** is not listed. Asking for it says where it is. Neither it nor its branch is touched, and no new agent gets its name.
- **Git's automatic cleaning is off** in the daemon's calls: it prunes too. So is `rerere`, which writes in `.git` itself.
- **A branch can't be deleted there,** because Git rewrites `packed-refs` for it. The branch stays, and the harness says how to delete it.

**Stopped halfway,** by a kill or a full disk:
- **A new worktree** is locked in Git, with the reason `ruvi-harness: being made`, until all its files are there. Found like that, it counts as gone and is made again.
- **A removed worktree** gets another name first, then its files go. What a stopped removal left goes with the next one.
- **A lock that Git left** on a worktree or an agent's branch goes before the daemon first uses that worktree. Later ones stay, since they can be of a Git that runs.
- **An agent's Git directory** with such a lock, or with a link that leads elsewhere, is made again.

**Why:** a half-made or half-removed worktree looked whole. The agent got stuck on Git's lock, or the next checkpoint recorded the missing files as deleted by the agent. In a sandbox every Git ends with the service, so this would happen more often.

**Checked:** 311 kills at random moments of create, checkpoint, pack, proof copy and removal, and 38 full disks. No commit was lost and no worktree was taken for a whole one. The version before failed after 22 kills.

**Rejected:**
- Send the pack through a pipe to `git index-pack`: it reads and checks every object a second time.
- Write in all of `.git`, with `config` and `hooks` closed: Git also takes programs to run from other files there.
- Delete the branch by editing `packed-refs`: that is the user's file, and Git may be writing it.
- Delete old locks by their age: the clock can change, and a slow Git is not a dead one.

**Limits:**
- Your own `git gc` still cleans the project. Until it runs, checkpoints leave loose objects.
- When you remove your last worktree, Git deletes `.git/worktrees`. A sandbox can't make it again, so no agent starts until Ruvi is closed and opened again. The error says so.
- If you run Git by hand in an agent's worktree at the moment the daemon first uses it, the daemon can remove your Git's lock.
- In a repository that uses reftable, a lock Git left on the project's own `reftable` directory stays.
