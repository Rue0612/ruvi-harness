# 0088. A command has its own /tmp and loopback

Accepted, 2026-12-28. Changes [0073](./0073-an-empty-cache-for-each-command.md).

**Decision:** in Zone C, a command that builds or runs programs sees its own temporary directory at `/tmp`. There, it may run programs and create Unix sockets. It may also use TCP between its own processes.

**Which ones:**
- The commands an agent can run in `shell_cargo` and `verify`: `cargo check`, `cargo test`, `cargo clippy` and `cargo fmt --check`.
- The same commands when the harness itself runs them: the proofs and mutation tests of a review, and the tests of a team (of a task, of a goal together, and between goals).
- Not Git, nor what only reads, searches or edits files.

**What stays closed:**
- **Network:** each command has a loopback of its own, with nobody else on it. No internet, none of your computer's ports, no other command.
- **Files:** it writes to the agent's worktree, its build directory and this `/tmp`, as before. Sockets go only in `/tmp`.
- **Afterwards:** the directory is deleted when the command ends. Each command gets a new one, so what an unfinished one left is never used again; it goes with the agent's own directory.

**Why:** the tests of many projects start a server and talk to it, or write a program and run it. In this repository over 100 failed for that alone, so an agent couldn't check its own work. A command could already run anything it wrote to the worktree.

**Why `/tmp`:** the path of a socket has at most 107 bytes, and the directory's real path took most of them. Scripts also write to `/tmp` without asking `TMPDIR`.

**Rejected:**
- Your real `/tmp`: other programs keep sockets and files there.
- A loopback for each agent: one command could leave something for another to talk to.
- Sockets in the worktree: they would stay after the command.

**Limit:** a program can't make a sandbox of its own, so tests that need one still skip or fail.
