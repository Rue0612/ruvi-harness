# 0016. An agent's home is read-only, except the directories its driver lists

Accepted, 2026-12-24. Decision 0083 removes `home_files`.

**Decision:** the private home of [0003](./0003-agent-launch-and-login.md) is mounted read-only, so an agent can't change its own settings or login.
- `home_writable` lists the directories in it that stay writable. The driver gives the default in `[driver]`, like the other keys of [0006](./0006-agents-installed-by-ruvi.md), and a key you write replaces it. For Claude Code it's only where it keeps its conversations.
- A `home_writable` directory can't hold a home file, or be one. The agent doesn't start. [0093](./0093-a-fixed-file-in-a-writable-directory.md) lets a fixed file be right inside one.
- `copy = true` in `home_files` is refused. It gave the agent a login file it could change.
- `TMPDIR` stays writable and is outside the home.

**Why:** settings decide what an agent may do, so only you change them. A closed home with a short list of exceptions also covers settings files we don't know about.

**Rejected:**
- Protect only the known settings files: a new release of an agent can read another one.
- Keep `copy = true` for logins that expire: a new login comes from the agent's own program, outside the harness. Run it once, and new agents use it.
- A new home for each turn: agents keep the conversation there.

**Cost:** an agent that writes anywhere else in its home gets an error. Its driver must list that directory.
