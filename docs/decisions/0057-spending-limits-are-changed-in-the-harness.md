# Spending limits are changed in the harness

Changes [decision 0008](./0008-per-agent-spend-cap.md) on where a limit is
set. Since [decision 0074](./0074-one-daemon-that-ends-cleanly.md) what all
agents spent counts for each day, also after the daemon ended.

## Context

A limit is something the user raises often, when a warning says it is close.
It was a key of `config.toml`, and raising it meant editing the file and
restarting the daemon, which also reset what was counted.

## Decision

- The user changes limits in a window: `l` on the start screen, `<C-l>` in a
  chat, and `L` on a card of the map. It counts at once, also for an agent
  that stopped at its limit.
- Three things can be changed: the limit of all agents together, the limit of
  each agent that starts, and the limit of one running agent.
- The first two are kept in `<shared dir>/limits.json`, for all projects
  ([0081](./0081-one-service-for-each-project.md)). A figure the user never
  chose keeps the value of `config.toml`. The third lasts while the agent
  runs, as its count does.
- All agents together always have a limit.
- Only the daemon's socket takes `limit/set`, so only the user's side can
  call it. No tool of an agent leads there.
- A warning names the key instead of a key of `config.toml`.

## Consequences

`config.toml` only sets the value a limit has before the first choice. To go
back to it, delete `limits.json`.
