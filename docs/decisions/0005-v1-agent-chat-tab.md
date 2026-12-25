# 0005. Agent chat tab in v1

Accepted, 2026-12-16. [0020](./0020-chat-blocks-and-pending.md) replaces how the text is written. [0024](./0024-saved-chats.md) replaces the command: it lists the chats.

**Decision:**
- `:Harness chat <id>` opens a tab in the agent's worktree, with a transcript and an input box at the bottom (Ruvi decision 0022). Never a side panel or split (Ruvi decision 0004).
- During `agent/prompt`, the daemon sends `agent/output { id, turn, kind, text }` on the same connection. `kind` is `text`, `tool` or `status`. The final answer doesn't change.
- The plugin adds the text with `editor/stream`, and each `ui/input/submit` is a new prompt. Tool questions still use `ui/confirm` (decision 0004).
- The other `:Harness` commands stay as shortcuts.

**Why:** people expect to talk to an agent in a chat. Streaming on the same connection adds no new trust, and the text stays untrusted.

**Rejected:**
- Only `:` commands: unusable for a real conversation.
- A side panel: against Ruvi decision 0004.
- Polling: wastes CPU.
