# 0084. The agents' work has a repository of its own

Accepted, 2026-12-27. Replaces the lines of [0080](./0080-git-writes-only-its-data.md) marked *for now*, and changes where [0018](./0018-git-directory-per-agent.md), [0041](./0041-accepted-code-reaches-running-agents.md), [0069](./0069-a-worktree-in-use-is-locked.md) and [0070](./0070-finished-worktrees-are-cleaned.md) keep commits and branches.

**Decision:** the daemon keeps the agents' branches, commits and worktree records of each project in a Git repository of its own, `<data dir>/git/<project>`. It only reads the project's `.git`.
- **What an agent starts from is copied** before its branch is made: that version with all its files and, when it has work you did not commit, your last commit too. A later start brings only what changed since the one before. Older history is read from the project, and nothing depends on it.
- **Every commit the daemon makes is copied whole before a branch names it.** Git doesn't write a file that the project has already, not even one that nothing there uses, and the project may delete it. So each commit is packed again with those files in it, and Git's cleaning leaves these packs alone. A commit made by hand in an agent's worktree is copied by the next checkpoint, or before the worktree is cleaned away. A checkpoint works on a copy of the worktree's index, which takes its place only once the commit is whole, and before the branch moves: one that is stopped halfway leaves nothing that needs the project.
- **The review starts where the agent did,** which is saved with its branch. It used to be worked out from the project's history. If somebody merged by hand, it starts at the newest commit both have.
- **From the project's Git configuration** come only how files compare and which files have more rules. `info/exclude` and `info/attributes` are copied. All of it is read again each time the daemon opens the project. A project whose configuration names a program is refused, as before. Files with rules are read byte for byte, up to 4 MB, and only when they are files.
- **In a sandbox of Ruvi's,** the daemon first checks that it can't write in the project's `.git` or in anything directly in it, and refuses the project if it can.
- **Your ignore rules for every project** are in your home, which is not in that sandbox. There the daemon takes them only from the file that Ruvi names in `RUVI_SERVICE_IGNORE`. Without it, or when the project names an ignore file that can't be seen (it then counts in place of yours, as in Git), nothing is copied and the error says why: a file you never commit must not get into an agent's copy.
- **The project of an agent's worktree** is found by where the worktree is. Its `.git` file, which an agent could change, is not read for that.

**Agents from before** stay as they are, in the project: their branches, files and records are not listed, changed or deleted, and no new agent gets the name of one whose files are there. Asking for one says where its files or its branch are.

**Why:** a service that can write in `objects` and `refs` can still damage your repository, and no list of folders closes that. Now it needs no right to write there at all. Your `git branch` has no agents' branches, `git push --all` doesn't send them, and files you never committed are not copied into your repository.

**Rejected:**
- Repair the index after a stopped checkpoint: Git reads the lost text in many places, and what is read again can be saved with other line endings.
- Only borrow from the project, with no copy: when you amend a commit and Git cleans up, an agent that started from it loses its files.
- Copy all of the history: slow and large, and agents never see it.
- A clone for each agent: the same copy once for each.

**Refused, with the reason:** a partial clone, because files are missing until a server is asked; a repository that borrows its objects from another; and, as before, a submodule or a bare repository. Shallow clones and your own linked worktrees work. In a SHA-256 repository agents work, but a review can't read their commits, as before.

**Cost:**
- The branches are not in your repository, so `git merge ruvi/agent/...` finds nothing there. What a review can't hold, such as a binary file, is copied by hand from the agent's worktree.
- Each project takes one compressed copy of a version, and then what changed: 3 MB for 950 files, 123 MB for 18,000. It counts in the disk limit.
- If you delete the data directory, work you did not accept goes with it.

**Limits:**
- If you commit or `git add` by hand in an agent's worktree a text that only the project has, and the project deletes it before the next checkpoint, no checkpoint works there. The file on disk stays.
- Nothing cleans this repository yet. What removed agents left stays in it, also files you had not committed when an agent started.
- If you move the project to another folder, it is a new project to the harness. The agents' work stays under the old one, and shows again when you move it back.
- If you bring an agent's branch into the project by hand and then start another agent, the review of the first may show what you have already.
- Merging one of your commits in an agent's worktree needs its id. Your branches have no name there.
- Where the daemon may write in the project, as when you start it by hand, Git renews the time of objects the project has already. Nothing else is written.
