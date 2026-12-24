# 0020. The chat sends blocks, and says what waits for you

Accepted, 2026-12-24. Replaces how [0005](./0005-v1-agent-chat-tab.md) writes the transcript. Follows Ruvi decision 0032.

**Decision:**
- **Blocks:** the plugin sends typed blocks of plain text, and the agent's text streams into its own. Ruvi draws them.
- **Opening a block:** a review goes to its tab, with its map. A tool's line opens the file it names, in the agent's worktree. The agent picks those words, so only a file inside the worktree opens, links followed.
- **What waits for you:** an open review until it ends, a tool's question until its answer, your reject reasons until they are sent, and a failed turn until you open it or write again. A new chat with the same agent shows the reviews and reasons that still wait.
- **Reject reasons** go ahead of your next message and are kept until a turn that carried them succeeds. A rejection never starts a turn.

**Why:** a review or a question is easy to miss in a long chat. Only the plugin knows when each one is done.

**Rejected:**
- Dropping the reasons when the message leaves: a failed turn loses them.
- Taking any path a tool names: the agent could make you open a file outside its worktree.
