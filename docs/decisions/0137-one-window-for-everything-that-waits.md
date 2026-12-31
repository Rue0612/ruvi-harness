# 0137. One window for everything that waits

Accepted, 2026-12-31. Rue approved its drawings on 2026-12-30, and the window over the map the day after. Changes [0004](./0004-tool-permission-asks.md), [0026](./0026-tool-questions-in-the-chat.md) and [0049](./0049-a-team-waits-for-your-yes.md): an answer can be given outside the agent's chat, and several can leave together.

**Decision:** `p` on the card of the project or of a team opens a window with everything that waits for you there. It covers the whole map, also with few lines in it.
- **The calls that wait are answered in it:** those of teams, those of agents that the project's chat opened, and new names in a contract. Each is a card with the whole request and the agent's reason ([0131](./0131-the-reason-of-a-call.md)) as a quote with its name.
- **`y` or `d` marks an answer, and `S` sends the marked ones.** The rest go on waiting. The same key again takes a mark off. Nothing is chosen beforehand, and there is no "accept all".
- **They leave one after the other,** through the same methods as from a chat. One that fails stays with the reason, and the others go on.
- **Everything else is a line that opens:** a request for access, a review, a plan, a stuck task, an AI's plan that ran out, and what an open chat needs from you.

**What protects you:**
- `y` counts only for a card that was whole on the screen for `question_delay`: Ruvi holds the key until then (Ruvi decision 0142). An older Ruvi would send it at once, so there the window doesn't open.
- A request too long to show can only be denied, with the same limit as in a chat.
- A yes is for that exact call, once, by its hash. A call that changed is another card, and the mark of the old one is gone.
- The window names a card by its `id`, never by its line, which can be another card's by the time a key arrives.
- Marks are only in memory. Closing the window, also to open something from it, forgets them and sends nothing.
- Only a key of yours sends. No agent reaches these methods, and neither does the AI of the project's chat.
- Only this Ruvi's own project ([0085](./0085-open-ruvis-tell-each-other.md)).

**What is looser than before:** you can answer an agent of a team without opening its chat, and several answers leave with one key.

**Limits:** a question of a chat that you opened is still answered in that chat, and is still a no after five minutes. So is a request for access, whose command you write there. Both come to this window later.

**Rejected:**
- A page of its own instead of a window: Ruvi would need a new kind of tab.
- Send each answer at once: one wrong key could not be taken back.
- One key that allows all: you would say yes to what you didn't read.
