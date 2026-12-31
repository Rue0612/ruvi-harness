# 0118. An agent the project's chat opened waits for your yes

Accepted by Rue, 2026-12-29, as the fourth of the seven steps of [0110](./0110-one-chat-for-each-project.md).

**Decision:** what an agent opened from the project's chat asks of you waits as long as it takes, and you can answer it in the project's chat.

- **It waits with no time limit.** The agent is told that you will answer later, and ends its turn instead of holding its place. Its line says `needs you`. The question is still there after Ruvi or the daemon starts again.
- **It is asked where you are.** The project's chat shows it at its end, with the agent's name, the whole input and the same answers as anywhere, plus `Open its chat`. While an answer runs there, a new question waits for its end. The agent's own chat asks it too, and one answer settles both.
- **It goes on by itself.** Your answer starts one more turn of the agent, which hears what you said. When no agent may start then, it waits for a place, and its chat says so.
- **A yes is for that exact call, once.** The daemon keeps the hash of the call that you saw. Another call, or the same one again, asks again.
- **Requests for a command wait the same way** ([0102](./0102-an-agent-asks-for-a-command.md)). You still write the command. A yes makes the agent go on; a no is never told to it, as before.

**Changes what was accepted before:**

| Before | Now |
| --- | --- |
| No answer in 5 minutes is a no, except for a team ([0049](./0049-a-team-waits-for-your-yes.md)) | Also except for an agent that the project's chat opened. A chat you open yourself still gets the no |
| A permission is answered only in the agent's own chat ([0049](./0049-a-team-waits-for-your-yes.md)) | Also in the project's chat, for the agents it opened |
| An agent hears of an allowed command with your next message ([0102](./0102-an-agent-asks-for-a-command.md)) | An opened agent goes on at once |

**Why:** you ask for work here and leave. A no after five minutes throws that work away, and a question that only shows in a chat you never opened is one you don't see.

**Rejected:**
- Keep the agent's turn open while it waits: it holds a place and a sandbox for hours, and ends with the daemon.
- Let the AI of the project's chat answer or repeat the question: only you may allow, and it would cost tokens.
- Allow for the rest of the chat: each call is a different one.

**Limits:**
- Each answer costs one more turn of the agent.
- Up to five calls of an agent wait. Another is refused until you answer.
- A question goes with its chat after `saved_chats_days`. With `0` it is only in memory, and ends with the daemon.
- Stopping the agent drops what it asked.
