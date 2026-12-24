# 0019. A tool question carries the whole call, or isn't asked

Accepted, 2026-12-24. Replaces the cut `input` of [0004](./0004-tool-permission-asks.md).

**Decision:**
- The `input` of `agent/confirm` is never cut. A call over 1500 characters, or a tool name over 200, is refused without asking. The agent hears why, and the chat says so.
- `summary` is still cut to 200 characters when the input is there, because the input says it all. Without an input, a longer summary is refused.
- Control and invisible characters show as `\u200b`.
- The plugin refuses a question that Ruvi's dialog can't take whole.
- Ruvi scrolls a question that doesn't fit the window, and takes an answer only after its last line.

**Why:** you only allow what you could read. The rule `shell` has since [0015](./0015-shell-tool.md) now covers every tool.

With `--build-permission-mode default`, which asks about each edit, an agent has to split a long edit.

**Rejected:**
- Cut the text and say so: you could still allow something you didn't read.
- A higher limit: Ruvi's dialog takes 2000 characters, and nobody reads more than that before each answer.
