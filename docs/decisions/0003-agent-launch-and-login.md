# 0003. API keys through the proxy, subscriptions through the agent's own login

Accepted, 2026-12-15. Decision 0006 renamed the table to `agents` and lets Ruvi install drivers. Decision 0016 makes the home read-only and removes `copy = true`. Decision 0058 gives the agents a login of their own, and decision 0083 removes `home_files`.

**Decision:** each agent is a table in the user's config, read only by the daemon.
- **API key:** `inject` names a host, a header and a file with the value. The daemon reads it at start, adds it to the canary scanner, and the proxy sends it (decision 0002).
- **Subscription:** the unmodified agent logs in by itself. Its login files (`home_files`) are mounted read-only in its private home, or copied with `copy = true`. The harness never reads, stores or forwards the token, but the agent can see it. Its requests to the provider are encrypted, so the secret check doesn't apply to them ([`ARCHITECTURE.md`](../../ARCHITECTURE.md) §3).
- The harness sets `HOME`, `PATH`, `TMPDIR`, `GIT_CONFIG_GLOBAL` and the proxy variables. `env` can't.
- Each agent has its own worktree, home, proxy and quota. `agent/stop` keeps the worktree.

**Why:** Anthropic's terms don't let another app store or pass on a Claude.ai login, so its own client must log in. Read-only means an agent can't replace the login, and the allowlist limits where it could send it.

**Rejected:**
- Inject a `claude setup-token` token: against the terms.
- Subscription token in an environment variable: same problem, and the agent can read it.
- `claude` outside the sandbox: gives up Zone A.

**Open:** with a read-only file, `claude` can't save a refreshed token. If long sessions break, use `copy = true` or decide again.
