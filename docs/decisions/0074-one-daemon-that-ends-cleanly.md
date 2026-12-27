# 0074. One daemon for each data directory, and how it ends

Accepted, 2026-12-27. Decision [0083](./0083-ruvi-makes-every-sandbox.md) removes its socket and `stop`. Changes [0033](./0033-a-team-on-disk.md) (which teams go on by themselves) and [0057](./0057-spending-limits-are-changed-in-the-harness.md) (when the count of a limit starts again).

**Decision:**
- **One daemon.** It holds the system's lock on its data directory itself until its process ends. A second one is refused, also with another socket. A crash gives the lock back, so nothing has to be cleaned by hand. No file of the directory takes part, because the plugin can write there: a deleted file must not hide a daemon that runs.
- **A daemon whose socket is gone or was replaced ends by itself,** as with `stop`. Nobody could reach it any more, and removing the plugin must leave no process behind.
- **`ruvi-harnessd stop`** ends it and returns once its process is done with the data. No daemon is fine too.
- **`daemon/retire`** makes place for a new version or a changed config. No new turn starts. Turns that run, with their commands and questions to you, then proofs and sign-ins, end by themselves, and the daemon ends after them. `{ "now": true }` doesn't wait. It needs an open Ruvi, since something has to start the next daemon, and is dropped when the last one closes.
- **A request that comes too late gets the error `-32009`:** it was not done, so the client sends it again to the next daemon. That includes a message that waited behind the turn that ran.
- **After a retire, teams go on by themselves,** if the next daemon starts within 5 minutes. After anything else they are paused, as in 0033. What an agent was to hear next is kept with its goal, and the end of the daemon never counts as a failure of an agent.
- **`--exit-when-unused`:** the daemon ends after 30 seconds with no open Ruvi and no work. An open Ruvi is a connection that sent `daemon/attach`; the system closes it even when Ruvi crashes. Work is a turn, a proof, any other request, and a team that can go on without you. A sign-in left open, the renewal of a login, a team that waits for you or for a free place, or a client that only looks, is not. Without the flag the daemon stays.
- **What all agents spent is counted for each day,** in all projects ([0081](./0081-one-service-for-each-project.md)), and kept on disk. Closing Ruvi ends the daemon, and must not clear a limit. The count goes back to zero with the first message, approval or team you start on a later day, never by itself at midnight: a team that works at night gets no second budget. A count that can't be read lets nothing start, and the message names the file ([0081](./0081-one-service-for-each-project.md)).
- **`daemon/status`** also has `retiring`, `waitingFor`, `indexer`, `configChanged` and `configError`. With a config that is wrong now, `configChanged` is false: the next daemon could not start, so nobody should end this one.

**Why:** two daemons started together could both take the socket, and then wrote the same chats and teams. An update had to kill agents at work.

**Rejected:**
- A lock file in the data directory: the plugin can delete it, and then two daemons run and `stop` believes that none does.
- A file with the process number: it stays after a crash, and another process can get the number.
- End at once and start the turns again: they cost tokens, and what they did twice may not be the same.
- Keep the messages that wait in the daemon's files: the client still has them, so nothing new needs to be on disk.
- Teams always go on: nobody may be there, and agents cost tokens.
- A new count at every start: closing Ruvi would clear every limit.

**Limits:**
- A count that began while the computer's clock was far ahead stays until that day. It is never dated back by itself: a clock that jumps back for a moment, as with an empty battery, would clear every limit. At a limit the message says so, and raising the limit lets agents go on. To start a new count, close every Ruvi, wait until the daemons ended and delete `day-spend.json` in the shared directory.
- With `saved_chats_days = 0` nothing of a chat or a team is on disk. So a retire also waits until you end the open agents and goals, and an end for any other reason loses them.
- Code you accepted that waits for an agent's next step is only in memory ([0041](./0041-accepted-code-reaches-running-agents.md)). An agent that was idle when the daemon ended doesn't get it. Its review still joins it.
- The limit of one agent still counts from when that agent started.
- The system has to be able to lock a directory. Where it can't, as on some network disks, the daemon doesn't start and says why.
- `stop` can't end a daemon older than this decision, and says so.
