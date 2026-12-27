# 0063. A short password, key or token in `.env` stops the launch

Accepted, 2026-12-27.

**Decision:** when a `.env` name says its value is a password, key or token, and a loader could read fewer than 6 characters from it, the agent is not started. The message names the line and the key, never the value. A name says so when one of its words is `KEY`, `PASS` or `PWD`, or ends like `PASSWORD`, `SECRET`, `TOKEN` or `CREDENTIALS`. It doesn't when its last word makes it a setting, such as `PORT`, `TTL` or `LENGTH`. Empty values and switches such as `true` or `0` don't count. Names with `PWD` are now protected too, like the others.

**Why:** the secret check doesn't look for values under 6 characters, which appear in too much ordinary text. A real secret that short would leave unnoticed even where the check applies ([`ARCHITECTURE.md`](../../ARCHITECTURE.md) §3), so it is made longer before an agent runs.

**Limits:** the name is all the harness has. A short secret under another name is not recognized.

**Rejected:**
- Looking for short values too: a port or `true` would stop agents all the time.
- Every name the harness hides (`API`, `AUTH` and so on): `API_PROVIDER=aws` would stop the launch.
