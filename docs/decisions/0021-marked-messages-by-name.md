# 0021. Marked messages reach the agent by name

Accepted, 2026-12-24. Follows Ruvi decision 0032 and [0020](./0020-chat-blocks-and-pending.md).

**Decision:**
- **The prompt names each marked message** in the harness's own words, by number, ahead of yours: "your last message in this chat", "an open review of your work", "your tool call on `src/lib.rs`". It never quotes them.
- **A file is named** only when it exists in the agent's worktree and its name has nothing but ASCII letters, digits and `/ . _ -`. Otherwise it is "a tool call of yours".
- **`chat_read`** gives the text of one message by its number. The plugin sends the marked texts beside the prompt, up to 1 MiB, and the daemon keeps them for that agent and that turn. Marks past the limit are left out, and the chat says so.

**Why:** the agent wrote most of what the chat shows. Quoted in your message, its words would read as yours. File names are the agent's choice too, and one with spaces can be a sentence. With only the marked texts in the daemon, there is nothing else to read by mistake.

**Rejected:**
- Quoting the messages in the prompt, even in a fence: agent text inside your words.
- A tool that reads the whole chat: more than you chose to share, and the daemon would have to keep it.
- Refusing the message when the marks are too long: you would lose what you wrote.
