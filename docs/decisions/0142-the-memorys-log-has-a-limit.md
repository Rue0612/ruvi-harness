# 0142. The memory's log has a limit

Accepted, 2026-12-31. Changes §3 and §5 of the [memory design](../memory-design.md).

**Decision:** the event log of a project's memory is cut back once it has 32 MiB.

- **Only old results of commands go.** When a new segment starts and the log has 32 MiB, it keeps the last 32 results of each command, since a surprise is computed from no more, and of those the newest 16 MiB.
- **What happened to a note always stays:** that it was written, read, confirmed, promoted, quarantined or deleted. So does one event of each day, because notes fade by days with activity.
- **A note is read once a day.** More reads on the same day don't make it stronger and aren't logged.
- **Each segment is replaced whole,** through a new file. A crash leaves a log that lost some of those results, never a damaged one. Sequence numbers never repeat.

**Changes:**

| Before | Now |
| --- | --- |
| Nothing rewrites the log ([§3](../memory-design.md#3-storage)) | Its size does. Deleting a note still doesn't |
| Each read of a note counts as a use (§5) | Each day with a read does |

**Why:** the daemon reads the whole log when it opens a memory, and nothing ever left it. Results are its largest part and have no use after the 32 newest of the same command. How often one agent reads a note in a day says how that agent works, not what the note is worth.

**Rejected:**
- Stop writing at the limit: the memory would learn nothing more, and nobody would see why.
- Delete the oldest segments: they say where the oldest notes come from.
- A key in `config.toml`: what goes has no use, so there is nothing to choose.

**Limits:**
- A command that was last run very long ago can lose its results. Its next failure then counts as less of a surprise and may leave no note.
