# 0012. No agents where the repository's Git config names a program

Accepted, 2026-12-23

**Decision:**
- Before every Git command, the daemon lists the repository's own config, worktree config included. If a setting names a program or includes another file, the command doesn't run, so no agent starts and no checkpoint is made.
- The answer names the setting. If you set it yourself, move it to `~/.gitconfig`, which the daemon doesn't read.
- Settings are recognized by how their name ends (`command`, `cmd`, `program`, `hook`, `helper`), by a list of the others (`clean`, `smudge`, `textconv`, `driver`, `sshCommand` and so on), and by values that Git runs (`!…`, `ext::…`).
- `core.hooksPath` and `core.fsmonitor` don't count: the daemon turns them off. Aliases don't either: Git runs one only when you type it.
- Git LFS projects are refused too, for now. LFS works through such programs, and without them an agent sees pointers instead of files.

**Why:** the daemon's Git runs as you, outside the sandbox. A folder that you received with its `.git` brings someone else's config. A `git clone` doesn't. Checking the ends of names also covers settings that newer Git versions add.

It costs one more Git process per command, about 1 ms.

**Rejected:**
- Overriding each setting with `-c`: `filter.<name>.*`, `merge.<name>.*` and `hook.<name>.*` have names that the repository chooses.
- Our own clean config, as the reader has: safest for reading, but `worktree add` and `commit` need the real repository. It is the way to support LFS later.
- Asking: a yes would run the program as you.
