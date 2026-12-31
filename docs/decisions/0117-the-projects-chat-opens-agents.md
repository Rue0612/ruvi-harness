# 0117. The project's chat opens agents

Accepted by Rue, 2026-12-29, as the third of the seven steps of [0110](./0110-one-chat-for-each-project.md).

**Decision:** in the project's chat you ask for work, and its AI opens an agent for each separate thing.

- **Your message is the yes.** The AI has one new tool, `open_agent`, which works only while it answers a message of yours. It can't start by itself, or after you cancelled. One message opens at most five agents.
- **The agent gets your message word for word.** The AI adds only the agent's part, on one line, and up to ten files or folders to start from. Each must be in the files the agent starts with, and only its path goes on, with a line number at most. Code writes the rest, so nothing it read reaches the agent as if you had said it. The AI can't choose the agent's program, model, mode or limits: it is the one for `Chats` in the AI models window.
- **It is an agent like any other:** its own worktree and sandbox, a place among `max_global_agents`, its own spending limit, the same questions before a tool, and a review before anything reaches your files.
- **One line for each,** under the answer that opened it, with how it is doing: `working`, `needs you`, `review ready`, `finished`, `failed`, `stopped`. Once one ended, another line at the end of the chat says so, after the answer that may be running. The daemon notes all of it, at no token.
- **`<CR>` on a line opens the agent's chat,** or its review when one waits. `m` goes to its card on the map. Work to review is in the pending list until its chat is open, which has the review itself. It is there once, also after Ruvi closed ([0125](./0125-reviews-wait-after-ruvi-closes.md)).
- **It works with no chat open.** Closing its tab doesn't stop its turn, unlike a separate agent's: its line still shows it. It rests after each turn, holds no place then, and starts again with your next message in its chat.
- **With `saved_chats_days = 0`** the copy of your message in its chat stays in memory, as in the project's chat. These agents stay open after their turn, because a chat that isn't saved can't start again.

**Changes what was accepted before:**

| Before | Now |
| --- | --- |
| The project's chat only reads ([0110](./0110-one-chat-for-each-project.md)) | It still changes no file, runs no command and approves nothing, but it opens agents that do work |
| Closing the tab of a chat cancels its turn ([0005](./0005-v1-agent-chat-tab.md)) | Not the turn of an agent that the project's chat opened |

**Why:** you had to choose where to ask before you asked, and open a chat for each thing.

**Rejected:**
- Let the AI write the agent's instructions: it costs tokens, drops things you said, and lets text it read in a file speak for you.
- Ask before each agent opens: you just asked for the work, and nothing it does reaches your files without a review.
- Tell the AI when an agent ends: it would spend tokens to say what a line already says.

**Limits:**
- An AI tricked by a file it read could open an agent for a wrong part while it answers you. The line shows it at once, the part is one short line, and the agent has no more rights than one you open.
- What an agent asks of you waits in the project's chat ([0118](./0118-an-opened-agent-waits-for-your-yes.md)).
- You can't talk to an open agent from the project's chat, only in its own.
