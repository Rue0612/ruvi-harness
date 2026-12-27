# 0067. An agent's Git directory has no text of env files

Accepted, 2026-12-27.

**Decision:** the Git directory made for an agent (decision 0018) leaves out the text of every `.env` and `.envrc` that Git tracks, the same files the sandbox hides in the worktree (decisions 0064 and 0066).
- **In Git's output,** their text is `hidden-by-ruvi-harness`, in the version the agent starts from and in every checkpoint.
- **`git status` and `git diff`** take them as unchanged: what the sandbox shows in their place isn't the agent's work.
- **Commit ids stay the real ones,** and the repository, checkpoints, reviews and merges keep the real files.
- **A text that an ordinary file has too,** such as a `.env` equal to `.env.example`, stays: the agent reads it there.
- **A directory from an older version** is made again. Its history starts at the agent's last checkpoint.

**Why:** a file hidden in the worktree has to be hidden in Git as well. What isn't in the directory can't be shown by any command.

**Limits:**
- Git still names each file, its size and the id of its text.
- Only these names count. A secret in a file with another name is readable, in the worktree and in Git.
- Whoever has the repository can read what was committed. Change a password that got into Git.

**Rejected:**
- Refusing `git` commands that name these files: a rule for each command is easy to get wrong.
- Leaving the text out without a replacement: `git show` and `git log -p` would stop with an error.
- Commits without these files: every id would differ from yours, and the harness would have to translate them.

**Cost:** one more listing of the version for each checkpoint.
