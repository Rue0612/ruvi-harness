# 0008. Each agent has its own spend cap, set by the user

- Status: accepted
- Decided by: Rue, 2026-12-16

## Context
`ruvi-harnessd` has one spend cap for all agents together:
`max_session_tokens` (2,000,000) and `max_session_cost_micros` (US$ 25),
counted since the daemon started. Rue decided that the cap is per agent.

A cap can only count what an agent reports, and today that is:

| Agent kind | What arrives | Gaps |
| --- | --- | --- |
| `driver` | `usage` event: input tokens, output tokens, cost. The protocol does not say whether they are per turn or running totals | A turn that fails, times out or crashes is not counted, even when the driver sent `usage` first |
| `driver`, Claude Code | One event when the turn ends | Tokens leave out subagents. Claude Code 2.1.277 and later reports `total_cost_usd` as the running total of a resumed session, and driver 0.1.1 passes it through, so the harness over-counts (reproduced with 2.1.346; fixed in driver 0.1.2, `ruvi-harness-claude-driver` PR 3). The figure is a client-side estimate |
| `acp` | Nothing: the adapter drops `usage_update` | ACP offers an optional running `cost`. Its `used`/`size` are context occupancy, not consumption. Token totals exist only in an unstable schema feature |

## Decision

### Where the cap lives
Two optional keys in `[plugin.ruvi-harness.config.agents.<id>]`, with the
global names:

```toml
[plugin.ruvi-harness.config.agents.claude]
max_session_cost_micros = 5000000   # US$ 5
max_session_tokens      = 3000000   # optional; the first one reached counts
```

The cap applies to **each running agent**: `claude-1` and `claude-2` each get
US$ 5. Only the user's config sets it; a driver's own defaults cannot.

Unset means no per-agent cap. The global cap still applies.

### The global cap stays
Same keys and defaults, as the ceiling over all agents. Stopping and starting
an agent gives it a fresh per-agent budget, so only the global cap bounds the
total.

### What counts
- A `usage` event is the spend of **that turn only**. Whoever reads a running
  total (the Claude driver, the ACP adapter) reports the difference.
- Every field of `usage` is optional: absent means unknown, not zero.
- Usage is counted as soon as it arrives, so a turn that then fails still
  counts.
- The ACP adapter reads the `cost` of `usage_update` when its currency is USD.
  It reports no tokens.

### When the cap is reached
The turn in progress finishes and its answer carries a warning. The agent
stays running with its worktree, and refuses further prompts with an error
naming the agent, the figure, the cap and the key. The other agents are not
affected. `on_quota_exhausted` is **not** used.

To continue, stop the agent and start another, or raise the key and restart the
daemon.

### Agents that report nothing
- `max_session_tokens` on an `acp` agent is a config error, since ACP gives no
  token count.
- An agent with a cap, whose turn ended normally without the capped figure,
  refuses further prompts: the cap cannot be enforced, and the user asked for
  one. One turn is spent before this is known.
- An agent without a cap keeps running, and each answer without usage warns
  that the global cap is not counting it.

### `:Harness stats` (not built by this decision)
The daemon keeps the counters per running agent. The command would list them
next to the caps, as text or in a new tab:

```text
agent     tokens   cost (estimated)   state
claude-1  430k     $1.84 / $5.00      ok
gemini-1  ?        ?                  no usage reported
all       430k     $1.84 / $25.00
```

## Rationale
- Reusing the global names keeps one vocabulary for one idea.
- A budget error must stop spending: it never moves work to another paid agent.
- A cap the user wrote must not be silently unenforced.

## Limits
This is a guard against runaway spend by a well-behaved agent, **not a security
boundary**: the figures are self-reported, and a hostile agent can report less.
A hard limit belongs in the provider account. The cap is checked between turns,
so one long turn can pass it by any amount.

## Alternatives rejected
- **Per-agent cap instead of the global one:** stopping and starting an agent
  would reset all accounting.
- **One budget shared by all agents of the same table:** one runaway `claude`
  would block every other `claude`.
- **A non-zero default per agent:** the user sets the cap; the global default
  already protects a user who set nothing.
- **Reuse `on_quota_exhausted`:** it is about a provider's quota. `wait` never
  recovers a budget, and `fallback` spends elsewhere after the user said stop.
- **Meter at the egress proxy:** the only trusted source, but it cannot read a
  subscription's TLS tunnel and needs a parser per provider API.
- **Estimate tokens from the text:** misses cache reads, tool results and
  subagents, which are most of the spend.
- **Stop the turn mid-way:** no agent reports usage during a turn today.
  Passing the remaining budget to `claude --max-budget-usd` can be added later
  as a driver protocol field.
