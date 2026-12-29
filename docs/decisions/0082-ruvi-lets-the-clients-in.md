# 0082. Ruvi's service lets the clients in

Accepted, 2026-12-27. Decision [0083](./0083-ruvi-makes-every-sandbox.md) removes the daemon that is started by hand. Changes how clients reach the daemon in [0074](./0074-one-daemon-that-ends-cleanly.md). Rue decided that services run only in a sandbox.

**Decision:**
- **The daemon doesn't listen** when Ruvi's service (`ruvi-services`) runs it. Ruvi's service listens outside the sandbox, checks that the client is the same user (`SO_PEERCRED`), and passes the open connection in.
- **`RUVI_SERVICES`** names the socket between the two. When it is set, the daemon binds no socket. If it can't be reached, or `--socket` is given too, the daemon ends. It never listens instead.
- **The words:** the daemon sends `{"method":"connections/take"}` once it has the data. Ruvi's service lets clients in only from then on, and sends `{"method":"connection"}` for each, with exactly one descriptor beside the line. Anything else ends the daemon. Only that client is dropped when its descriptor isn't a connected Unix stream, or when the system has no room for it.
- **The end:** a daemon that leaves closes its writing half. Ruvi's service stops listening and closes too. Whoever was passed in between gets the error `-32009` and asks the next daemon. The daemon waits 5 seconds at most for this, so neither keeps the other alive. When Ruvi's service closes first, the daemon stops, since nobody can reach it any more. That is how Ruvi ends it: `ruvi-harnessd stop` is for one started by hand.
- **The plugin** connects to `serviceSocket`, which Ruvi gives it in `initialize`, and then never looks in its data directory.
- **Started by hand,** without `RUVI_SERVICES`, the daemon listens and checks as before. This goes away once Ruvi's service also makes the agents' sandboxes.

**Why:** inside its sandbox the daemon can't tell who connects: the kernel shows it a client outside as process 0. The check has to be where it can be made.

**Rejected:**
- Listening inside and trusting the directory's permissions: one check less.
- Listening when Ruvi's service doesn't answer: whoever makes it fail would get in without its check.
- The path in the answer of `service/start`: a window that opens, or a completion, needs it without starting anything.
- Asking for sandboxes on the same connection: the answers would mix. Each request opens its own.

**Limits:**
- When the system gives the daemon no memory at all, its process dies, as any program's. The kernel frees its data, and the next use starts it again.
- A client above the most that fit at once, or passed after those 5 seconds, is closed without an answer, and the user sees an error.
- The daemon trusts Ruvi's service for the check. It can't repeat it.
- The words `connections/take` are open to every program in the daemon's sandbox, so Ruvi's service accepts them only once for each start. Agents and commands run in other sandboxes, which never get that socket.
