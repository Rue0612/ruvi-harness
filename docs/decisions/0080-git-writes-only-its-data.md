# 0080. The daemon's Git writes only Git's data

Accepted, 2026-12-27. Prepares the daemon to run in a sandbox of Ruvi's. The lines marked *for now* are replaced by [0084](./0084-a-repository-of-the-harness.md): the agents' branches are not in the project's `.git` any more, and the daemon writes nothing there. The rest holds in the repository the harness has for them. Changes how [0018](./0018-git-directory-per-agent.md) packs and how [0070](./0070-finished-worktrees-are-cleaned.md) removes.

**Decision:** *for now*, in the project's `.git`, the daemon writes only in `objects`, `refs`, `logs`, `worktrees` and `reftable`. These are the directories Ruvi's `git-write` opens. It works when each is a mount of its own, and when it can't see the user's other files.
- **An agent's pack** is made in the agent's own Git directory from its first byte. Git reads the project's objects and writes none there. Nothing passes through the daemon.
- **The daemon never runs `git worktree prune`.** In a sandbox, your worktrees in other folders look gone, and it would delete their records. Only the record of the worktree being made or removed goes.
- **An agent kept under another data directory** (*for now*) is not listed. That is also so after you move the project to another folder. Asking for it says where it is. Neither it nor its branch is touched, and no new agent gets its name.
- **Git's automatic cleaning is off** in the daemon's calls: it prunes too. So are `rerere`, relative paths and other settings of the project that make Git write in `.git` itself.
- *For now,* **in a submodule or a bare repository** no agent starts, as before. The error now says why.
- *For now,* **a branch can't be deleted there,** because Git rewrites `packed-refs` for it. The branch stays, and the harness says how to delete it.

**Stopped halfway,** by a kill or a full disk:
- **A new worktree** is locked in Git, with the reason `ruvi-harness: being made`, until all its files are there. Found like that, it counts as gone and is made again. When the kill left the record's `commondir` empty, most Git commands fail in the whole project. The harness writes that file when it opens the project.
- **A removed worktree** gets another name first, then its files go. What a stopped removal left goes with the next one.
- **A lock that Git left** on a worktree or an agent's branch goes before the daemon first uses that worktree or branch. Later ones stay, since they can be of a Git that runs. One also stays while a Git that somebody else started works there, such as yours with its editor open. The next use looks again.
- **An agent's Git directory** that was not made to the end, has such a lock when the daemon first uses it, or has a link or file that leads Git elsewhere, is made again.
- **The harness's own copies,** where tests and proofs run, are made again when they can't be brought back.

**Work that Git can't read.** Git passes over a directory it can't open with only a warning, and never looks into a repository that is already recorded inside the worktree. That work would be left out of a commit, and removed with the worktree.
- **When Git tells of an error of the system,** or fails, the daemon gives the owner its rights back on what the agent closed, and asks again. If Git still can't read all of it, nothing is committed, and only a removal that discards the work goes on. What Git says holds names the agent chose, so little is excused, and most of it only after the daemon could open all of the worktree itself: a directory deleted meanwhile, and ignore rules that Git goes on without, such as links in their place. For anything else Git runs again, ten times at most.
- **A repository inside the worktree** counts as work when its directory is not empty or can't be read. No Git command looks into it. For that, a checkpoint is made with `write-tree` and `commit-tree`: with nothing to commit, `git commit` compares the files of such a repository too. Only one checkpoint of an agent runs at a time.
- **Rights are only given in the worktree.** No link is followed, also when the agent swaps one in at that moment.

**Why:** a half-made or half-removed worktree looked whole. The agent got stuck on Git's lock, or the next checkpoint recorded the missing files as deleted by the agent. In a sandbox every Git ends with the service, so this would happen more often.

**Checked:** 4,367 kills at random moments of create, checkpoint, pack, proof copy and removal, and 195 full disks. No commit was lost and no worktree was taken for a whole one. The version before failed after 22 kills. One kill left the empty `commondir`, which is mended since: 1,779 of the kills came after that.

**Rejected:**
- Send the pack through a pipe to `git index-pack`: it reads and checks every object a second time.
- Write in all of `.git`, with `config` and `hooks` closed: Git also takes programs to run from other files there.
- Delete the branch by editing `packed-refs`: that is the user's file, and Git may be writing it.
- Delete old locks by their age: the clock can change, and a slow Git is not a dead one.

**Limits:**
- *For now,* your own `git gc` still cleans the project. Until it runs, checkpoints leave loose objects.
- *For now,* when you remove your last worktree, Git deletes `.git/worktrees`. A sandbox can't make it again, so no agent starts until Ruvi is closed and opened again. The error says so.
- The daemon tells a Git that runs by its name and directory, on Linux. In a sandbox it can't see yours, outside of one it misses a Git started in another directory with `--git-dir`, and it doesn't know other programs that write in a repository. If one of those has a lock there when the daemon first uses the worktree, the lock can go.
- A merge you started by hand in an agent's worktree has to be finished or stopped before the next checkpoint.
- *For now,* in a sandbox, an agent that could not be made, as on a full disk, leaves its new branch. It is listed as gone.
- In a repository that uses reftable, a lock Git left on the project's own `reftable` directory stays.
- What the agent puts in place of a repository that is already recorded inside the worktree is not committed. The worktree then counts as having work, so only discarding removes it.
- A worktree where Git could not read something, and that has more than 128 directories inside one another, a path the system can't open or a name with an end of line, is not committed. It can be removed by discarding its work.
