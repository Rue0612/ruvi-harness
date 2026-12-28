# 0015. Agents run any command through `shell`, in Zone C

Accepted, 2026-12-24. Replaced by [0089](./0089-no-shell-tool.md): there is no `shell` tool.

**Decision:** a new MCP tool, `shell { command }`, runs one `bash` command line in the agent's Zone C.
- **Reach:** no network and no login. It can change the agent's worktree and build directory; `.git` is read-only. 120 seconds at most.
- **You're asked each time,** by the daemon itself, in the dialog of [0004](./0004-tool-permission-asks.md). No answer, or an answer after the turn ended, is a no.
- **The question carries the whole command,** never a shortened one. One over the limit of 0004, or with control or invisible characters, is refused before you're asked.
- **Plan mode** neither lists nor runs it.
- **Each command starts fresh** at the root of the worktree. Nothing it leaves in the background survives.
- **Output:** the first 20 and last 40 lines, then the handle for `output_read`.

**Why:** `shell_cargo` and `shell_git` cover only two programs. The daemon asks because it's the one that runs the command: a program in Zone A can call the socket without the agent asking first.

**Rejected:**
- Trust the agent to ask: the daemon can't tell whether it did.
- An `args` list instead of a command line: agents write pipes and `&&`, and would wrap them in `bash -c` anyway.
- Cut a long command in the question: you'd allow something you didn't read.
- One session kept open between commands: `cd` and variables would carry over, but it needs its own tests first.
