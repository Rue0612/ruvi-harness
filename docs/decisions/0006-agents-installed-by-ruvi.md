# 0006. Agents are `agents.<id>` tables, and Ruvi installs their drivers

Accepted, 2026-12-16. Decision 0083 removes `tool_paths` and `home_files`. [0087](./0087-only-the-sites-you-list.md) renames `egress_hosts` to `sites`, which has no driver default.

**Decision:**
- `backends` becomes `[plugin.ruvi-harness.config.agents.<id>]`. The old name is refused with an error that names the new one.
- An agent can name a driver by `url` and `version`. `ruvi --sync` downloads it, checks its SHA-256 and pins it in `packages.lock` (Ruvi decision 0025). Only the agents you list are downloaded.
- The daemon runs `<ruvi data>/plugin-sidecars/ruvi-harness/<id>/bin/<executable>` with `args`. If it's missing or came from another `url`, the agent doesn't start and the error says to run `ruvi --sync`.
- The driver's `ruvi-sidecar.toml` has defaults in `[driver]` for `egress_hosts`, `env`, `tool_paths`, `home_files` and `home_writable` ([0016](./0016-read-only-agent-home.md)). A key you write replaces its default completely. `inject` and timeouts have no driver default.
- `command` stays for a driver you build, instead of `url`.

**Why:** you write one short table and get the same lock and checksum as plugins. The driver's author knows which hosts and files it needs.

**Rejected:**
- All drivers in the harness release: everyone downloads every driver.
- A `claude` agent by default: plugin config is always explicit.
- The daemon downloads drivers: a second downloader, and network in the trusted daemon.
- The name `drivers`: wrong for ACP agents, which have none.
- The name `providers`: sounds like the company behind the model.
- No `config` level: Ruvi would have to reserve key names in every plugin.

**Open:** the daemon checks the driver's `url` but not its `version`. That would need a semver crate.
