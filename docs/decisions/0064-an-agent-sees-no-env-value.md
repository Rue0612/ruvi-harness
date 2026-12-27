# 0064. An agent sees no value of the worktree's `.env`

Accepted, 2026-12-27.

**Decision:** the `.env` in an agent's sandbox keeps the names and hides the rest: every value, whatever its name, and every comment.
- **A sensitive key** shows a canary, as before. The canary and the real value stop the agent when a request that the proxy can read carries them.
- **Any other value** shows `hidden-by-ruvi-harness`. That text never stops the agent, so reading ordinary settings doesn't either.
- **A value that looks like a credential** counts as a secret under any name: an address with a password, a setting that names a secret inside the value, a known token format, or long random text.
- **Comments** count like the rest: a sensitive key that was commented out, and each word that looks like a credential.

**Why:** a name can't tell whether its value is harmless, as in `DATABASE_URL`. Hiding costs little, and stopping costs a lot, so the harness hides everything and stops the agent only on a clear sign. This changes what decision 0062 says about comments: they are no longer copied.

**Cost:** tests that an agent runs see `hidden-by-ruvi-harness` where a program expects a port or a mode, and may fail because of it. An agent also stops when it sends a credential that ordinary files repeat, such as the address of a local database.

**Limits:** hiding the values works for every agent. Stopping the agent needs a request the proxy can read, so not one to the model with a subscription ([`ARCHITECTURE.md`](../../ARCHITECTURE.md) §3). A short or word-like password under an ordinary name is hidden, but doesn't stop the agent.

**Rejected:**
- Stopping on every value: `NODE_ENV=development` would stop agents all the time.
- A canary for every value: opening the file would always stop the agent.
- More sensitive names, such as `URL`: a password under any other name would stay readable.
