# 0138. A lost conversation asks to go on in a new one

Accepted, 2026-12-31. Extends [0024](./0024-saved-chats.md), [0042](./0042-choosing-the-ai-model.md) and [0060](./0060-an-ended-sign-in-asks-in-the-chat.md).

**Decision:**
- **A driver answers `driver/prompt` with error `-32003`** when the provider no longer has the session, and only when nothing of the message reached the AI. Any driver can use it. If the turn already showed something, the harness treats it as any other failure.
- **The chat asks, each time:** "The AI no longer has this conversation", with `Send and go on` and `Not now`. The card has no approve key, and says how much is sent at most. Before a yes, nothing goes to the AI.
- **`Send and go on` calls `chat/start_over`.** The agent keeps running and opens a new session, and then your message goes out again by itself.
- **The new conversation is told what one that changes AI is told:** the rules ([0090](./0090-every-conversation-starts-with-the-rules.md)) and the messages of the chat, up to 32 KiB. Your message that got no answer is not told twice.
- **`Not now` gives the message back to the box,** and the next one asks again.
- **The project's chat** starts again with its own text ([0110](./0110-one-chat-for-each-project.md)).
- **An agent of a team** can't show the card in the middle of its task: the team pauses and names the agent. Send it a message in its chat to get the card, and then resume the team.
- The worktree, the changes, the reviews, the spending and the agent's id stay.

**What is sent again:** the chat's messages, your rules and `AGENTS.md`, to the same agent and provider that had them. There is no new kind of text and no new recipient. The messages are about 8,000 tokens at most (4,000 in the project's chat), plus the rules, and count in the limits.

**Why:** a provider can delete a conversation, or never save it. With Claude Code 2.1.358, a program killed 0.2 s after its start left a file with no conversation in it. Until now every later message of that chat failed the same way, and only a new chat helped. Sending the chat again costs tokens, so you decide.

**Old and new versions together:** the protocol stays version 1.

| | Older harness | Newer harness |
| --- | --- | --- |
| Older driver | the chat says why it failed | the same |
| Newer driver | the same, with another number | asks to go on |

**Rejected:**
- Go on without asking: it spends tokens that you didn't choose to spend.
- Look for words such as "No conversation found": they change between versions, and the harness would know one AI.
- Another session id from `driver/session_open`: the driver only learns of the loss at the message, and an older harness would go on without saying that the AI forgot everything.
- Create the session again inside the driver: it has none of the chat's messages.

**Limits:**
- What the AI had read and thought is gone, so it reads files again.
- The Antigravity driver doesn't send the code yet. What its program answers for a lost conversation must be seen first.
