# 0114. Tools you add speak MCP from a sandbox of their own

Accepted, 2026-12-29. Follows [0089](./0089-no-shell-tool.md) and [0101](./0101-commands-you-allow-are-exact.md). Needs Ruvi decisions 0108 (a sandbox opens its own terminals) and 0109 (sidecars under several keys).

**Decision:**
- **You add a tool** with a `[plugin.ruvi-harness.config.tools.<id>]` table. Ruvi installs it from its releases as it does a driver. Without a table no agent sees one, and a repository can't add any.
- **It is a program that speaks MCP over stdio,** revision 2026-07-28, which has no handshake. The harness only calls it (`tools/call`), and passes on nothing but its text and PNG images.
- **What agents are told of it is fixed by the installed version:** the name, description and schema in its `ruvi-sidecar.toml`. The harness never asks the running program for them, so it can't change them later. A name of the harness's own tools, hidden characters and more than 8 KiB are refused.
- **You write what it may have,** in `allow`:
  - `terminal`: open terminals inside its sandbox.
  - `run-project`: run what the agent built, with the rights of `cargo test` ([0088](./0088-a-command-has-its-own-tmp.md)).

  A tool says what it needs, and gets only that. If a version needs more than you wrote, no agent starts and the message says what to add. The same goes for a tool that isn't installed.
- **It runs in Zone C,** as commands do: the agent's worktree, no network, no key or login. It can't change its own program.
- **It stays open between calls,** so it can keep a terminal running. It ends with the agent's turn, with the agent, or after `idle_secs` without use. As many can be open as `max_global_commands` says, counted apart from the commands ([0123](./0123-commands-wait-for-their-turn.md)). One that takes too long, or answers something else than MCP, is ended too.
- **Plan mode** refuses it; it stays on the list ([0104](./0104-plan-mode-has-the-same-tools.md)).
- **The project's chat has none** ([0110](./0110-one-chat-for-each-project.md)): it only reads, and a tool can change files.

**Why:** agents need to try programs with a screen, and the parts for that, such as reading a terminal and drawing a picture, don't belong in the harness. MCP is what agents already speak, so a tool can be tested with any of them.

**Limits:**
- A tool can lie in its answers, as any program the agent runs can. The sandbox holds what it does, not what it says.
- With `run-project`, a tool can run any code of the project, which `cargo test` does already.

**Rejected:**
- Take the list of tools from the program: a new text could give the agent orders after you chose the tool, and a list that changes makes the provider read the whole conversation again.
- A protocol of our own: one more for each author to learn, for no gain.
- Leave out a tool that can't be used and start the agent anyway: it would work without the tool, and nobody would notice.
- Keep it open between turns: an agent that waits for you would hold a program and one of the commands that others need.
