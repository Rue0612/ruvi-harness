# 0137. One window for everything that waits

Accepted, 2026-12-31. Rue approved its drawings on 2026-12-30, and the window over the map the day after. Changes [0004](./0004-tool-permission-asks.md), [0026](./0026-tool-questions-in-the-chat.md) and [0049](./0049-a-team-waits-for-your-yes.md): an answer can be given outside the agent's chat, and several can leave together.

**Decision:** `p` on the card of the project or of a team opens a window with everything that waits for you there. It covers the whole map, also with few lines in it.
- **The calls that wait are answered in it:** those of teams, those of agents that the project's chat opened, and new names in a contract. Each is a card with the whole request and the agent's reason ([0131](./0131-the-reason-of-a-call.md)) as a quote with its name.
- **`y` or `d` marks an answer, and `S` sends the marked ones.** The rest go on waiting. The same key again takes a mark off. Nothing is chosen beforehand, and there is no "accept all".
- **An agent that asks for a command ([0102](./0102-an-agent-asks-for-a-command.md)) is a card too.** `w` opens the same window as in its chat, where you write the command and read it alone. `s` does it for a command you allowed that has changed ([0112](./0112-you-see-and-remove-what-you-allowed.md)). What you choose there is a mark, and the card shows the command until `S` sends it.
- **A call that a chat you opened asks about is a card too,** the first ones, since only they end by themselves: each says in how many minutes no answer is a no ([0004](./0004-tool-permission-asks.md)). Your answer goes to the same wait as one given in the chat, and the first counts. The question then leaves the chat, which says what you chose.
- **They leave one after the other,** through the same methods as from a chat. One that fails stays with the reason, and the others go on.
- **Everything else is a line that opens:** a review, a plan, a stuck task, an AI's plan that ran out, and what an open chat needs from you, such as a question that isn't about a call.

**What protects you:**
- `y` counts only for a card that was whole on the screen for `question_delay`: Ruvi holds the key until then (Ruvi decision 0142). An older Ruvi would send it at once, so there the window doesn't open.
- A request too long to show can only be denied, with the same limit as in a chat.
- A yes is for that exact call, once, by its hash. A call that changed is another card, and the mark of the old one is gone.
- The window names a card by its `id`, never by its line, which can be another card's by the time a key arrives.
- You write the command, never the agent. When a file of it changes before the answer arrives, the daemon refuses the yes, and the card says so. The window where you write closes when its request ends.
- A mark is no answer. In a chat that you opened, one that isn't sent in time is a no, and the card says so. It falls with its question and never goes to the next one, also for the same call.
- Marks are only in memory. Closing the window, also to open something from it, forgets them and sends nothing.
- Only a key of yours sends. No agent reaches these methods, and neither does the AI of the project's chat.
- Only this Ruvi's own project ([0085](./0085-open-ruvis-tell-each-other.md)).

**What is looser than before:** you can answer an agent of a team, or of a chat that you opened, without going to its chat, and several answers leave with one key, also one that allows a command always in the project.

**Limits:**
- A question of a chat is only in the window of the Ruvi that asks it ([0077](./0077-a-turn-outlives-its-ruvi.md)).
- When the minutes on a card change, its text does, so Ruvi makes you have it on the screen for `question_delay` again before `y` counts.
- A call to a tool with the name of one of the harness's own is a line that opens the chat: the card would not show all of it.

**Rejected:**
- A page of its own instead of a window: Ruvi would need a new kind of tab.
- Send each answer at once: one wrong key could not be taken back.
- One key that allows all: you would say yes to what you didn't read.
