# 0003. Agent launch and login: API keys by proxy injection, subscriptions by the agent's own login

- Status: accepted
- Decided by: Rue, 2026-12-15
- The table is now `[plugin.ruvi-harness.config.agents.<id>]`, and a driver
  can be installed by Ruvi instead of named by `command` (decision `0006`).

## Context
`agent/start` launches a real coding agent (Claude Code through its driver,
or any ACP agent) inside Zone A. The agent needs a credential for its
provider. Decision `0002` lets the egress proxy inject a header on a
credential host so the agent never holds the value. That works for an API
key. A Claude subscription (Pro or Max) is different: Claude Code's legal and
compliance page says third-party applications may not store, proxy or
otherwise intermediate the Claude.ai login of a subscriber, so the harness
cannot hold a subscription token and add it on the proxy side.

## Decision
Each backend is a `[plugin.ruvi-harness.config.backends.<id>]` table in the trusted
`~/.config/ruvi/config.toml`, read only by `ruvi-harnessd`:

- `kind` (`"driver"` or `"acp"`), `command`, `egress_hosts`, plain `env`,
  `tool_paths`, `home_files`, `inject` and `turn_timeout_secs`.
- **API keys:** an `inject` entry names a credential host, a header and a
  file holding its value. The daemon reads the file at start, registers the
  value with the canary scanner, and the proxy adds the header (decision
  `0002`). The value never enters Zone A.
- **Subscriptions:** the unmodified agent does its own login. Its credential
  files are listed in `home_files` and mounted **read-only** into the agent's
  private home; `copy = true` places a copy instead. The harness never reads,
  stores or forwards the token, and the agent can see it.
- `HOME`, `PATH`, `TMPDIR`, `GIT_CONFIG_GLOBAL` and the proxy variables are
  set by the harness and cannot be set through `env`.
- Each agent gets its own worktree, private home, proxy and quota lease;
  `agent/stop` ends the agent and keeps its worktree.

## Rationale
The proxy path keeps an API key out of the sandbox entirely, which is the
point of Ruvi ADR `0015`. For a subscription, letting the provider's own
client log in is the only option that follows Anthropic's terms. A read-only
mount means a compromised agent cannot replace the login, and the egress
allowlist still limits where it could send the token.

## Alternatives rejected
- **Proxy injects a `claude setup-token` subscription token:** the harness
  would store and intermediate a Claude.ai login, which the terms forbid.
- **Subscription token passed to the driver in an environment variable:**
  same problem, and the agent can read it anyway.
- **Running `claude` outside the sandbox as the user (what some other
  front ends do):** avoids the question by dropping Zone A, which this
  harness exists to keep.

## Open risk
A read-only credential file means `claude` cannot write a refreshed OAuth
token. If that breaks long sessions, `copy = true` or a later decision will
cover it; the first real run checks this.
