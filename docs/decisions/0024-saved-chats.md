# 0024. Chats are saved, and go on after their agent ended

Accepted, 2026-12-24. Changes [0023](./0023-map-of-agents.md): the first message is now on disk, as the chat's title. Changes [0005](./0005-v1-agent-chat-tab.md): `:Harness chat` takes no id. Changed by [0110](./0110-one-chat-for-each-project.md): in the project's chat each message expires alone, and the AI's conversation starts again.

**Decision:**
- **The daemon saves each chat** in `chats/` of its data directory: what the tab showed, and the agent's own memory (the `home_writable` directories of [0016](./0016-read-only-agent-home.md)). Only your user can read it. No sandbox sees it, except the memory, in the agent it belongs to.
- **`:Harness chat` lists the project's chats,** the last used first, without a search. `<leader>hc` and the start screen open the same list.
- **Opening a chat only shows it.** Its agent starts with your next message, or a question you ask in its review, with the same id, memory and worktree, so reading takes no place. A team's agent closes again after that turn.
- **A worktree that is gone is made again,** on the agent's branch if it is still there, else from your saved files ([0041](./0041-accepted-code-reaches-running-agents.md)). The agent is told that files may differ.
- **`saved_chats_days`** (30) counts from the last message. `0` deletes a chat when its agent ends. The daemon looks every hour. It never deletes the chat of a running agent, a worktree or a branch. A chat without a message goes when its agent ends, unless a team goes on with that agent (2026-12-28).
- **Deleting is for good, and asks first** (2026-12-26). Cancel is picked when the question opens and Delete has no letter of its own, so typing `dd` out of habit deletes nothing. For a running agent the question is "Stop and delete": the agent ends, then the chat goes.
- **A long chat's log is compacted,** and read by byte offset, so opening it costs no more than its size. A compaction that fails stops neither saving nor opening.
- An id stays taken while its chat is saved, so no other agent gets the chat.
- Seven messages: `chat/save`, `chat/list`, `chat/read`, `chat/delete`, `chat/continue`, `chat/reviewed`, which keeps how far you finished the agent's reviews, and `chat/place`, which says where the chat opens. When the worktree is gone it makes an empty directory in its place (2026-12-27), because a Ruvi tab needs one: before, opening such a chat started its agent.

**Why:** closing Ruvi or stopping an agent lost the conversation.

**Rejected:**
- `:Harness chat <id>`: nobody remembers ids, and the list shows them.
- The plugin saves the chats: two Ruvis would write the same files, and the daemon needs the memory anyway.
- Rebuild the chat from the agent's own files: each agent has its own format, and they lack reviews and your answers.
- Send the old text to a new agent: it costs the tokens again and loses the tool calls.
- Encrypt the files: the key would be beside them, for the same user.
- SQLite: lines added to a file are enough, with no new crate.

**Limits:** an answer that goes on after Ruvi closed is shown when you open the chat again ([0077](./0077-a-turn-outlives-its-ruvi.md)). Reject reasons not sent when Ruvi closes stay in the chat, but the agent doesn't get them.
