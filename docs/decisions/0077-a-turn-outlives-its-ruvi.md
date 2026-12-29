# 0077. A turn goes on without its Ruvi, and the next one shows all of it

Accepted, 2026-12-27. Lifts a limit of [0024](./0024-saved-chats.md): an answer that Ruvi's end cut off was missing from the chat.

**Decision:**
- **The daemon keeps each turn of a chat** from its start: the text, the tool calls, the questions with their answers, and how it ended. It goes once a Ruvi has saved the blocks the turn showed.
- **A chat that opens gets those turns from their start,** and goes on live with one that runs. A turn that ends in front of you opens its review, as always.
- **It follows the saved chats:** a turn that ended is a file in the chat's own directory, only for your user, gone with the chat. With `saved_chats_days = 0` it is only in memory, until the daemon ends.
- **There is a limit:** 1 MiB of text and 256 KiB of questions in a turn, and the last 4 turns that ended and nobody saw. The chat says when something was cut or lost.
- **A question goes to the Ruvi that opened the chat last,** then to the others, then to the one that sent the message. Nobody there is a no. The others see the question and its answer.
- **A question of the past only says what was asked and answered.** It is a note, not a request: no answer to it can allow anything.
- **A kept turn is not work.** It doesn't keep the daemon alive. One that runs does ([0074](./0074-one-daemon-that-ends-cleanly.md)).
- **Closing the chat's tab still stops the turn,** in any Ruvi that shows it. Closing Ruvi doesn't.
- **Only the Ruvi that sent the message asks at once about a plan that ran out** ([0075](./0075-a-plan-that-ran-out-asks-once.md)). Another one says that the agent stopped, and asks when you send a message there. Two that ask could both tell the agent to go on.
- **Every Ruvi names the blocks of a turn the same way:** the turn's key and the block's number in it. So one that shows the turn again changes the blocks the chat has, and adds none twice.
- The messages: `agent/prompt` takes `keep: true`. `turn/watch` tells `turn/kept`, and for each turn `turn/started`, `agent/output`, `agent/asked`, `agent/answered` and `turn/ended`. `turn/saved { key }` lets a turn go.

**Why:** the agent finished its work after you closed Ruvi, but the chat never showed what it did.

**Rejected:**
- The daemon writes the chat's blocks itself: what a block shows is up to the plugin, so two places would have to agree on it.
- Take the lines from the agent's own files: each agent has its own format.
- Keep every turn, also those the chat has: the same text would be on disk twice.

**Limits:** a message that waited for the turn is not sent once its Ruvi closed. The chat says so when you open it, and puts its text back in the box, without its images. A Ruvi that opens the chat while another one still has the message says the same, until that one sends it. A Ruvi whose chat is already open doesn't see the turns that another one starts. If two Ruvis watch the same turn end, each opens its review, and the agent may explain it twice. A daemon that crashes loses the turn that ran, except what a Ruvi had saved.
