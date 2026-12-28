# 0089. Agents have no `shell` tool

Accepted, 2026-12-27. Replaces [0015](./0015-shell-tool.md).

**Decision:**
- **No tool of an agent runs any command line.** `shell` is gone, and a call to it is refused as an unknown tool, with no question to you.
- **What still runs without asking:** `shell_cargo` (`check`, `test`, `clippy` and `fmt --check`), `verify`, read-only `git` through `shell_git`, and the file tools.
- **This holds until you can name the commands** an agent may run in a project, and an agent can ask you for one.

**Why:** an agent wrote the whole command line and you only said yes, so one yes without reading ran whatever it wanted. Deny by default is safer: an agent has a closed set and nothing else.

**What it costs:**
- An agent can't run a project's script, another build tool or `cargo fmt` to rewrite files.
- `cargo test` still runs code that the agent wrote, without asking. The sandbox contains it: no network, no login and no file of yours to change.

**Changes elsewhere:** the questions of [0004](./0004-tool-permission-asks.md) and [0049](./0049-a-team-waits-for-your-yes.md) stay, for what a driver asks. A card of a team says `Needs you: use a tool`.

**Rejected:**
- Keep asking for each command until the new way is built.
