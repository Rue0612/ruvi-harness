# 0049. A team waits for your yes

Accepted, 2026-12-26. Changes [0004](./0004-tool-permission-asks.md) for teams only: no answer is never a no.

**Decision:**
- **When an agent of a team makes a call that needs your yes, the harness keeps the call for you.** The agent is told that you were asked. It does what it can without the call, ends its turn and closes, so another task gets its place.
- **The call waits as long as it takes,** also after a restart. In a chat with an agent of your own, 0004 stays as it is.
- **Its card turns yellow and says so:** `Needs you: run a command`. Nothing opens by itself.
- **You answer in the agent's chat.** Ruvi's pending list has each call, plan, review and stuck task of the project's teams. `<CR>` on a call opens the chat on that question, and `<C-t>` shows its card on the map (Ruvi decision 0052).
- **The chat shows Ruvi's minimap** with the project's open goals and their agents, this one selected. A project with more than 64 of them shows only the goal.
- **Opening the chat starts no agent.** The question waits there until you answer: a chat that closes is no answer. A message of yours starts the agent again.
- **The answer is `team/allow`,** which names the goal, the task and the hash of the whole call you read. The agent opens again and hears the answer.
- **A yes is for that call, once.** Another input, or the same call a second time, asks again. A yes that the agent didn't use in the turn it heard of it is over.
- **A no doesn't stop the task.** The agent goes on without the call.
- **Up to 5 calls of one agent wait at once.** A sixth is refused, and you aren't asked.
- **The test doesn't judge a task while a call of it waits.**

**Why:**
- Nobody watches a team all the time. A no after five minutes would be the harness's answer, not yours.
- An agent that stayed open would hold a place, and its turn would end at its time limit.
- Only your key can answer: no agent reaches `team/allow`.

**Cost:** an agent that goes on after an answer takes one more turn.

**Rejected:**
- Refuse the call after five minutes, as in a chat.
- Hold the turn until you answer: it can't outlive a restart.
- A list of commands that are always allowed: 0004 rejected it.
- A box over the map, or a list at its side: a call is answered in the agent's chat, as any other ([0026](./0026-tool-questions-in-the-chat.md)).
