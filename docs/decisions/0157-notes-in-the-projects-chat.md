# 0157. Notes in the project's chat

Accepted by Rue, 2026-12-29, as the sixth of seven steps of [0110](./0110-one-chat-for-each-project.md). The small choices below were left open then.

Notes are what agents find out about a project ([0103](./0103-memory-is-on-by-default.md)). The project's chat could only search them.

**Decision:**
- **A new conversation starts with the titles of the notes you kept,** 2 KiB at most, before the last messages. Those that fit your message come first, then the others, because this chat is about the whole project. Only notes that are true for the code now. Other agents still get only the titles that fit ([memory design](../memory-design.md) §6).
- **Its AI can propose notes** with `memory_propose`, with the same limits and checks as any agent. It does so only in an answer to you, never when a stuck task woke it ([0139](./0139-the-projects-chat-plans-teams.md)).
- **One line for them at the end of the chat,** `2 notes to look at`, once the answer ends. This chat never ends, so when more notes come, that line moves to the end. `<CR>` opens the notes, to keep, change or leave out.
- **A note that you didn't keep reaches nobody,** not even the next conversations of this same chat. Another agent still finds its own.
- **A note that you change is checked in your files as you saved them.** Its agent ended with the answer.
- **The capsule has the ids of a chat's notes, never their text:** the newest 50. `project_status` names those you kept, and `memory_search` reads them.
- **After an alarm no note is taken from that chat,** and the agent is told so. This counts for every agent. Before, the note was quarantined and the agent was told that it was noted.

**With memory off** the chat works the same, without titles and without notes. With `saved_chats_days = 0` its AI can't propose notes, because nothing of this chat goes to disk then. It still gets the ones you kept.

**Changes what was accepted before:**

| Before | Now | Security |
| --- | --- | --- |
| Only an agent in Build proposes notes | The AI of this chat does too, and it is always in Plan | Looser: an agent that only reads can write a draft, as with the plan of a team |
| A conversation gets the titles that fit the message | In this chat it gets the others too, up to the same 2 KiB | Same: they are notes you kept, and its AI could search them |
| A task's own waiting notes come back to it | Not in this chat | Stricter: what a wrong conversation wrote can't lead the next one |
| A note after an alarm was taken and quarantined | It is refused | Stricter |

**Why:** each conversation of this chat is short, so without notes it reads the same code again. A note costs a line, and your yes stands between what one conversation believed and all the later ones.

**Rejected:**
- The notes' texts at the start of a conversation: they cost tokens in every one, and `memory_search` reads the few that matter.
- A card for each note: many questions for one answer.
- The notes of the agents it opened in the same line: they can come hours later, and each is easier to judge in the chat that wrote it.
- The text of a note in the capsule: a note you delete would go on living there.

**Limits:**
- After an alarm this chat writes no notes until you delete it, and its agent may be a new one by then. There is no way to take it back, as in [0154](./0154-notes-of-a-stopped-agent.md).
- A note that you change in the window of the notes gets a new id. The capsule has it after the chat's next answer.
- Whether titles that don't fit the message save more than they cost is not measured. That is step 7.
