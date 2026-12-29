# 0103. Memory is on by default

Accepted, 2026-12-29. Changes §3 and §8 of the [memory design](../memory-design.md) (Ruvi decision 0027). The rest of it holds.

**Decision:**
- **Memory is on, with a switch for each project.** The design kept notes off until a benchmark showed that they save tokens. The benchmark stays, to show the saving and to tune.
- **Notes hold facts about the code, never conversations.** So they aren't a history of what you did, and they age by decay (§5), not by a number of days.
- **A note has a title,** one line of up to 100 characters. A list can show titles alone, and an agent opens only the notes it needs.
- **A note says which task found it,** because an agent's note is only for that task until it is promoted (§4).
- **Limits of a note:** 2 KiB of text and 1 to 8 anchors.

**In the event log:** `note_created` can name the observation it is about, `confirmed` is your yes, and a `tombstone` says why. Nothing had written this format yet, so it is still version 1.

**Order of the writes:** the event of a new note goes before its file, and the tombstone of a purge before the deletion. A crash in between leaves an event without a file, which is reported and ignored, or a purge that ends the next time the memory opens.

**Why:** Rue wants every agent to start with what the earlier ones found, without turning anything on.

**Rejected:**
- Off until measured: nobody turns on what they don't know about, and nothing would be measured in real use.
- A new note that writes its file first: a crash would leave a file that nothing explains.
