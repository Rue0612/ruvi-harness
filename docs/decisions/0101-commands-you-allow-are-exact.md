# 0101. The commands you allow are exact

Accepted, 2026-12-29. Follows [0089](./0089-no-shell-tool.md). Design: [`docs/access-design.md`](../access-design.md).

**Decision:**
- **You write each command,** one program and its arguments. The agents of that project can pick it by its exact text and add nothing.
- **No shell reads it.** A text that a shell would treat in any other way than splitting it into words is refused: `|`, `&&`, `$`, `*`, `~`, a line break, a hidden character and so on. In single quotes they are plain text.
- **The list is kept outside the project,** in the harness's own data, one for each project. Agents, commands and the repository can't change it. A damaged list allows nothing.
- **A named file that changed stops the command** until you allow it again, and you are asked ([0112](./0112-you-see-and-remove-what-you-allowed.md)). That covers each argument, and what follows its first `=`. A file that appears where there was none counts too. The command gets the text you allowed, read-only, so a change after the check doesn't run either.
- **It runs with the rights of an edit,** in Zone C: it changes the agent's worktree, with no network. Unlike `cargo test` ([0088](./0088-a-command-has-its-own-tmp.md)), it has no loopback, no sockets and runs nothing from `/tmp`. This is the same for every command, so there is nothing to choose when you allow one.
- **Plan mode** refuses them; the tool stays on the list ([0104](./0104-plan-mode-has-the-same-tools.md)). The tool, `allowed_command`, is always there ([0102](./0102-an-agent-asks-for-a-command.md)).

**Why:** the harness gives an agent a closed set, and this lets you add to it without giving a terminal back.

**Refused, because it couldn't be watched or shown:** paths that start with `/` or have `..`, links, files that are not text or are larger than 256 KiB, and what sandboxes hide or protect, such as `.env`, `.git` and `.cargo`.

**Limits:**
- It's a warning, not a wall. What a named file calls or reads isn't watched: another script, a `Makefile`, a `build.rs`, what is in a named directory. The sandbox is what holds any damage.
- A command can't change a file that it names. Name its directory instead.
- A script that starts a server, or runs a program it wrote to `/tmp`, fails.

**Rejected:**
- Say for each command whether it runs programs of the project or only reads: one more question each time, and the answer would only matter to give more rights. If a command you use needs them, that is a new decision.
- Compare only a hash: the question about a change could not show it.
- Put every command in the tool's description: each new one would change what the agent was told at the start, and its cache with it.
