# 0006. Agents are `[...config.agents.<id>]` tables, and Ruvi installs their drivers

- Status: accepted
- Decided by: Rue, 2026-12-16

## Context
Decision `0003` made each agent a `[plugin.ruvi-harness.config.backends.<id>]`
table whose `command` points at a driver the user built or downloaded by
hand, with every egress host, tool path and login file written out. A user
who only has Claude Code installed had to fetch the Claude driver, put it
somewhere, and copy a long block of settings. Bundling every driver in the
harness release would make every user download drivers for agents they never
use.

## Decision
- The table is renamed `[plugin.ruvi-harness.config.agents.<id>]`. Its keys
  are unchanged otherwise; `backends` is refused with an error that names
  the new header (there are no users yet).
- An agent can name its driver by release instead of by path:

  ```toml
  [plugin.ruvi-harness.config.agents.claude]
  kind    = "driver"
  url     = "https://github.com/Rue0612/ruvi-harness-claude-driver"
  version = "0.1"
  ```

  `ruvi-plugin.toml` declares `[sidecars] config = "agents"`, so `ruvi --sync`
  downloads that release's executable, checks its SHA-256 and pins it in
  `packages.lock` (Ruvi decision 0025). Only the agents the user lists are
  downloaded.
- `ruvi-harnessd` runs `<ruvi data>/plugin-sidecars/ruvi-harness/<id>/bin/<executable>`
  with the agent's `args`. It reads Ruvi's `installed.toml` there and refuses
  to start the agent, saying to run `ruvi --sync`, when nothing is installed
  or it came from another `url`.
- A driver's repository gives defaults in its `ruvi-sidecar.toml` under
  `[driver]`: `egress_hosts`, `env`, `tool_paths` and `home_files`. A key the
  user writes in the agent's table replaces that default whole; `inject` and
  the timeouts have no driver default.
- `command` stays for a driver the user builds, and is exclusive with `url`.

## Rationale
- The user installs Claude Code and lists one short table; Ruvi's package
  manager does the download with the same lock and checksum rules as plugins,
  so the agent is reproducible on another machine.
- The driver's maintainer knows which hosts and files it needs, so the
  defaults live next to the driver and move with its releases.
- `agents` is what the user chooses (Claude Code, Codex, any ACP agent) and
  matches `:Harness start <agent>`.

## Alternatives rejected
- **Bundle the drivers in the harness release:** every user downloads every
  driver.
- **An implicit default `claude` agent:** plugin config is always explicit.
- **The daemon downloads drivers itself:** a second downloader with its own
  checksum and lock rules, and network access in the trusted daemon.
- **`drivers` as the table name:** wrong for `kind = "acp"` agents, which use
  no driver.
- **`providers`:** reads as the company that sells the model.
- **Drop the `config` level (`[plugin.ruvi-harness.agents.<id>]`):** Ruvi
  would need to reserve its own key names inside every plugin table.

## Open points
- The daemon checks that the installed driver came from the configured `url`
  but not that its version still matches `version`; Ruvi's sync keeps them
  in step. A version check would need a semver crate in the daemon.
