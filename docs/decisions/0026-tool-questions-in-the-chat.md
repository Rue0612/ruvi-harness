# 0026. A tool question from a chat is asked in the chat

Accepted, 2026-12-26. Changes where [0004](./0004-tool-permission-asks.md) and [0005](./0005-v1-agent-chat-tab.md) ask. Uses Ruvi decision 0045.

**Decision:**
- A tool question from a chat turn goes in its own block of the chat, with Deny and Allow once under it. Nothing opens over what you are doing.
- The block has the tool, the summary and the whole input (0019). The agent's name is the chat's.
- After five minutes without an answer it is still a no, and the block says so.
- `:Harness prompt`, which has no chat, still opens Ruvi's dialog. So does a Ruvi without decision 0045.

**Why:** the dialog came up over whatever you were writing. In the chat it waits until you go to it.

**Rejected:**
- A dialog when the chat isn't the open tab: it interrupts, and the statusline already counts what waits.
