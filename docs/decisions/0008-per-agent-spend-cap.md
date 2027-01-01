# 0008. Each agent has its own spend cap

Accepted, 2026-12-16. Decision 0017 stops ACP agents from starting, so the ACP rules below no longer apply.

**Decision:**
- `max_session_cost_micros` and `max_session_tokens` in an agent's table cap **each running agent**. The first one reached counts. Only the user sets them, never the driver. No value means no cap.
- The global caps stay: $25 and 2,000,000 tokens since the daemon started. A restarted agent gets a new budget, so only they limit the total.
- `usage` is the spend of that turn only. Whoever reads a running total reports the difference. A missing field means unknown, not zero. It counts on arrival, so a failed turn counts too.
- At the cap, the turn finishes with a warning. After that the agent keeps its worktree but refuses prompts, and other agents go on. `on_quota_exhausted` isn't used. To continue, start another agent, or raise the cap and restart the daemon.
- A capped agent that ends a turn without the capped number refuses more prompts. An agent without a cap keeps running, with a warning that the global cap doesn't count it.
- ACP agents report cost only when it's in USD, and no tokens, so `max_session_tokens` on one is a config error.
- `:Harness stats` shows each chat's tokens ([the screen](../screens/stats.md)). Spend next to the caps is in the window of limits.

**Why:** a budget must stop spending, never move it to another paid agent. A cap you wrote must never be silently ignored.

**Limits:** the numbers come from the agent, so this is **not a security limit**. Claude Code's cost is an estimate, its tokens leave out subagents, and drivers before 0.1.2 count too much. The cap is checked between turns, so one long turn can pass it.

**Rejected:**
- Only a cap per agent: restarting an agent would reset everything.
- One budget for every agent of a table: one runaway `claude` would block the others.
- A default cap: the global one already protects you.
- `on_quota_exhausted`: `wait` never refills a budget, and `fallback` would spend elsewhere.
- Count in the proxy: it can't read a subscription's TLS, and needs a parser for each API.
- Estimate from the text: misses cache reads, tool results and subagents, which are most of it.
- Stop in the middle of a turn: no agent reports spend during one. `claude --max-budget-usd` could help later.
