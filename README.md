# ruvi-harness

[![CI](https://img.shields.io/github/actions/workflow/status/Rue0612/ruvi-harness/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/Rue0612/ruvi-harness/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square)](./Cargo.toml)
[![GitHub Stars](https://img.shields.io/github/stars/Rue0612/ruvi-harness?style=flat-square&logo=github&label=Stars)](https://github.com/Rue0612/ruvi-harness/stargazers)
[![GitHub Sponsors](https://img.shields.io/github/sponsors/Rue0612?style=flat-square&logo=githubsponsors&logoColor=white&color=ea4aaa&label=Sponsor)](https://github.com/sponsors/Rue0612)

The first-party zero-trust AI coding harness for [Ruvi](https://github.com/Rue0612/ruvi): **one isolated Git worktree and branch per AI agent**, **harness-owned checkpoints**, **Three-Zone `bwrap + Landlock` OS sandboxing**, **portable `TaskCapsule` handoffs**, and **global cross-project quotas** owned by a user-level daemon.

> **Milestone `v0` shipped (`v1`–`v3` in progress):** the 4-crate workspace, Three-Zone sandboxing, the `ruvi-harnessd` supervisor, the thin `:Harness` plugin and the standalone `collective` CLI + MCP. Roadmap: [`TASKS.md`](./TASKS.md); design: [`ARCHITECTURE.md`](./ARCHITECTURE.md) and [`docs/decisions/`](./docs/decisions/README.md).

![Demo GIF: ruvi-harnessd starts Zone B on a 0700/600 daemon.sock with trusted policy, creates an isolated claude-1 worktree, blocks an escape write to the main repo via Landlock while committing the worktree edit onto ruvi/agent/claude-1, and persists TaskCapsule turns + QuotaExhausted fallback readable through standalone collective MCP](./docs/demo.gif)

## Workspace Architecture

`ruvi-harness` is organized as an acyclic 5-crate Rust 2024 workspace (see [`ARCHITECTURE.md`](./ARCHITECTURE.md)):

| Crate | Kind | Role |
| :--- | :--- | :--- |
| [`crates/collective`](./crates/collective) | lib + bin | Standalone `TaskCapsule` store and MCP CLI (`status`, `mcp`, `--data-dir`). Tracks deterministic per-turn state (`turn_count`, `provider_sessions`, `active_provider`, `paused_reason`). **Zero dependency** on `ruvi`, `ruvi-harnessd`, `ruvi-harness-sandbox`, or LLM SDKs. |
| [`crates/ruvi-harness-sandbox`](./crates/ruvi-harness-sandbox) | lib | Pure security & OS confinement crate (`bwrap --unshare-all` + Landlock launcher for Zones A & C, Landlock trampoline, single-parse strict ASCII `EgressHost` allowlist proxy + key injection over proxy-originated TLS, `.env` canary generator & kill-switch, symlink-safe `confine_path`, Tier 0/1/2 `ConsolePolicyBroker`, and Plan vs. Build schema filtering). |
| [`crates/ruvi-harnessd`](./crates/ruvi-harnessd) | lib + bin | User-level supervisor daemon (Zone B, TCB): `0700`/`0600` Unix socket + `SO_PEERCRED` verification, direct `~/.config/ruvi/config.toml` trusted policy reader, global cross-project quotas & budget circuit-breakers, N:N `Task ↔ Repository` + `RepoCollective` registry, hardened Git worktrees (crash locks, `.worktreeinclude`, retention pruning), unified `AgentBackend` (ACP v1 + `ruvi-harness-driver` v1), and `TaskCapsule` / `QuotaExhausted` lifecycle. |
| [`crates/ruvi-harness`](./crates/ruvi-harness) | lib + bin | Thin Ruvi external plugin bridging Ruvi Plugin API v1 (`:Harness`, `ui/notify`, `tab/open`) over `daemon.sock` (`listen-local`) and exposing `sandbox-exec`. Keeps zero `exec`, `network`, or `git-write` grants inside the editor plugin sandbox. |
| [`crates/ruvi-harness-indexer`](./crates/ruvi-harness-indexer) | bin | Confined `syn` parser helper for code cartography: blob bytes on stdin, bounded `sha256-ast1` symbol records and raw references on stdout. Run only by `ruvi-harnessd`, inside the sandbox; the daemon never links `syn`. |

## Why `ruvi-harness`?

- **One worktree per agent:** `:Harness new claude` checks out `ruvi/agent/claude-1` outside your repository, keeping your working tree, fuzzy file picker, and editor buffers untouched.
- **Harness-owned commits:** Agents can read repository history but cannot commit, rewrite `.git`, or run repository hooks or `core.fsmonitor` programs. Checkpoints are committed only by `ruvi-harnessd` after worktree `.git` identity verification.
- **Fail-closed Three-Zone sandboxing:** Every agent (`Zone A`) and offline console command (`Zone C`) runs inside top-level `bwrap --unshare-all` + Landlock with strict egress/canary protection; if the host kernel cannot enforce confinement, execution refuses to start rather than running unconfined.
- **Unbypassable global quotas & `QuotaExhausted` continuity:** `ruvi-harnessd` enforces global agent/command concurrency, disk, token, and cost limits from trusted user config. Hitting a quota pauses cleanly into a portable `TaskCapsule` (`on_quota_exhausted = "ask" | "wait" | "fallback"`) readable across providers or via standalone `collective mcp`.
- **Auditable engineering:** Rust 2024 edition, `#![forbid(unsafe_code)]` workspace-wide, `clippy::pedantic`, zero CVEs (`cargo deny`), zero npm, zero telemetry, every `.rs` file ≤ 500 lines and every function ≤ 100 lines.

## Commands & Interfaces

### Editor Commands (`:Harness` in Ruvi)

When `ruvi-harness` runs as a Ruvi plugin, `:Harness` forwards commands over `daemon.sock` to `ruvi-harnessd`:

| Command | What it does |
| --- | --- |
| `:Harness new {name}` | Creates an isolated worktree outside the project on `ruvi/agent/{name}-{n}` from current `HEAD` (`{name}` uses `a-z`, `0-9`, `-`, up to 32 chars). |
| `:Harness list` (or `:Harness`) | Lists agent worktrees for the active repository (marking manually deleted checkouts as missing with branch kept). |
| `:Harness open {id}` | Opens the worktree directory in a new Ruvi tab. |
| `:Harness checkpoint {id} [message]` | Commits all changes in `{id}`'s worktree onto `ruvi/agent/{id}` using trusted identity and message defaults. |
| `:Harness remove {id}` | Removes the worktree and deletes its branch unless uncommitted changes or unmerged commits would be lost. |
| `:Harness discard {id}` | Force-removes the worktree and branch, discarding uncommitted changes and unmerged commits. |
| `:Harness start {agent}` | Starts the configured agent `{agent}` in a new worktree, inside Zone A with its own egress proxy (see [Agents](#agents)). |
| `:Harness prompt {id} {text}` | Sends `{text}` to the running agent `{id}` and shows its reply when the turn ends. When the agent asks to run a tool, Ruvi's choice dialog asks you: Deny or Allow once ([decision 0004](./docs/decisions/0004-tool-permission-asks.md)). |
| `:Harness chat {id}` | Opens a new tab on the running agent's worktree with a read-only transcript and an input box docked at the bottom ([decision 0005](./docs/decisions/0005-v1-agent-chat-tab.md), Ruvi ADR 0022). `<CR>` sends the text as a prompt; the reply streams into the transcript as the agent writes it (plain text, control characters stripped, bounded per chunk and per turn). One turn at a time per tab; closing the tab mid-turn cancels the turn. Tool asks use the same dialog as `prompt`. Under `write_policy = "review"` each turn ends in one Ruvi review of the files the agent changed since its last review, each proposed only while your copy (open buffer or file) is still the text the agent started from; the rest (files you changed too, deletions, binary or large files) is listed in the review and the transcript for `git merge` of `ruvi/agent/<id>` ([walkthrough design](./docs/walkthrough-design.md) §2). A walkthrough of the change opens with the review: changed symbols in five groups, prerequisites first, with risks marked (§3). |
| `:Harness cancel {id}` | Stops the turn the agent is on; works while a prompt runs. |
| `:Harness stop {id}` | Ends the agent, its proxy and its private home. The worktree stays. |
| `:Harness running` | Lists the running agents. |

**Completion (Ruvi `:help plugin-completion`):** Typing `:Harness ` offers the subcommands at once, from the manifest. Once the plugin runs, the next word completes too: worktree ids for `open`, `checkpoint`, `remove` and `discard` (with their branch), running agent ids for `prompt`, `chat`, `cancel` and `stop`, and agent names for `start` (the daemon's `backend/list` answers with names and kinds only, never commands or environment). `new` takes a free name, so it offers nothing. Ruvi gives up after one second, so a daemon that is not running just means no suggestions.

### CLI & Daemon Binaries

```sh
# Start Zone B supervisor daemon (binds $XDG_DATA_HOME/ruvi/harness/daemon.sock by default)
ruvi-harnessd [--data-dir PATH] [--socket PATH] [--config PATH]

# Standalone TaskCapsule inspection and stdio MCP server (0 external harness deps)
collective [--data-dir PATH] status
collective [--data-dir PATH] mcp

# Landlock trampoline (invoked directly by Zone launchers or scripts)
ruvi-harness sandbox-exec [--read P] [--write P] [--execute P] [--network] -- PROGRAM [ARGS]
ruvi-harnessd sandbox-exec [--read P] [--write P] [--execute P] [--network] -- PROGRAM [ARGS]
```

### `ruvi-harnessd` & `collective` JSON-RPC Methods

- **Supervisor (`daemon.sock` newline-delimited JSON-RPC 2.0):**
  - `daemon/ping`, `daemon/status`
  - `quota/acquire`, `quota/release`, `quota/record_usage`
  - `task/create`, `task/list`, `task/attach_repo`, `task/detach_repo`, `task/record_turn`, `task/quota_exhausted`, `task/resume`
  - `repo/list`
  - `worktree/new`, `worktree/list`, `worktree/get`, `worktree/checkpoint`, `worktree/remove`, `worktree/unlock_stale`, `worktree/prune_finished`
  - `review/prepare {repoPath, id, since?}`: checkpoints the agent's worktree and returns `{base, head, plan}`, the files changed since `since` (or since the agent's fork point) as whole-file writes and deletions to propose in Ruvi's review, plus the files left for a git merge ([walkthrough design](./docs/walkthrough-design.md) §2), and `walkthrough`, the change as `ui/flow/open` parameters built at 0 tokens by the confined indexer (§3; `null` with `walkthroughError` when the indexer helper or `bwrap` is missing)
  - `review/explain {repoPath, id, base, head, path, qualname, kind, title, facts, question?, request}`: asks the agent that made the change to explain one walkthrough symbol, or answer `question` about it, in Plan mode with every tool ask denied. It waits for the agent's current turn to end; the answer is checked (one paragraph, no code, no secrets) and a plain explanation is cached on disk by what it depends on. `review/explain_cancel {request}` drops a question still waiting ([walkthrough design](./docs/walkthrough-design.md) §5 and §6)
  - `agent/start {repoPath, backend}`, `agent/prompt {repoPath, id, prompt, mode?, confirm?, diagnostics?}` (`diagnostics`: the editor's `editor/diagnostics` entries, read by the plugin as it sends the prompt; the agent's MCP tool `lsp_diagnostics` shows the part inside its worktree for that turn, [cartography design](./docs/cartography-design.md) §3), `agent/cancel {repoPath, id}`, `agent/stop {repoPath, id}`, `agent/list`, `backend/list` (ids and kinds, for completion)
  - Daemon to client, during `agent/prompt` with `confirm: true`: `agent/confirm {id, backend, tool, summary, input, timeoutSecs}`, answered `{"allow": true}` to run the tool once; anything else, or no answer in time, denies ([decision 0004](./docs/decisions/0004-tool-permission-asks.md)).
- **Unified Agent Control Plane (in-daemon `AgentBackend`):** speaks native **ACP v1** (`initialize`, `session/new`, `session/prompt`, `session/cancel`, `session/request_permission` answered with the agent's allow-once or reject-once option, never allow-always) and the out-of-tree **`ruvi-harness-driver` v1** protocol (`driver/{initialize,session_open,prompt,cancel,fork,shutdown,event}`) over bounded (`4 MiB`) stdio JSON-RPC 2.0. Both receive the agent's MCP server at session start (ACP `session/new` `mcpServers`, driver `session_open` `mcp_servers`): a daemon-generated stdio server running `<trampoline> mcp-bridge`, which joins the agent to its own MCP socket in Zone A with the same `1 MiB` per-message bound.
- **Standalone `collective mcp` Tools (`2024-11-05`):** `collective_list_capsules`, `collective_read_capsule`.

## Quick Start & Prebuilt Releases (ADR 0014)

Add the plugin to `~/.config/ruvi/config.toml` with the thin-plugin grants declared in [`ruvi-plugin.toml`](./ruvi-plugin.toml):

```toml
[plugin.ruvi-harness]
url     = "https://github.com/Rue0612/ruvi-harness"
version = "0.1"
allow   = ["ui", "review", "editor-read", "project-read", "listen-local"]
```

(The older `[[plugin]]` array and `[plugins.ruvi-harness]` forms are no longer read, as in Ruvi ([Ruvi ADR 0023](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0023-singular-plugin-tables.md)): `ruvi-harnessd` refuses to start and names `[plugin.ruvi-harness]` as the header to use, so the policy written there never silently becomes defaults.)

Tagged GitHub Releases (`.github/workflows/release.yml`, gated on the full CI suite via `workflow_call`) ship **plain prebuilt executables** for **`x86_64-linux`**, **`aarch64-linux`**, and **`aarch64-macos`** (`ruvi-harness-<target>`, `ruvi-harnessd-<target>`, `collective-<target>`) alongside **`SHA256SUMS`**. A release is published as soon as the Linux builds pass; the `aarch64-macos` executables and a refreshed `SHA256SUMS` are attached later, once the macOS build passes, and a failed macOS build never blocks the release (Ruvi ADR 0014 — never archives, and Ruvi never runs builds on install).

Start the supervisor daemon before invoking `:Harness` inside Ruvi:

```sh
ruvi-harnessd
```

For a developer checkout pinned by `rev`, build locally with Rust 1.89 or newer:

```sh
cargo build --workspace --release --locked
```

**Requirements:** Git in `PATH` with the fix for [CVE-2026-111760](./docs/cartography-git-access.md): 2.50.2+, or on a later line at least 2.51.3, 2.52.1, 2.53.1, 2.54.1, 2.55.1 or 2.56.1 (older git is refused), Linux 5.13+ with Landlock enabled and `bwrap` (`bubblewrap`) for full Zone A/C isolation (fails closed if OS confinement is unavailable), and Rust 1.89+ when building from source.

## Configuration

Every setting lives in `[plugin.ruvi-harness.config]` inside `~/.config/ruvi/config.toml` (all keys optional). As Zone B TCB, `ruvi-harnessd` reads `~/.config/ruvi/config.toml` directly and **never trusts repository-local config files** for permissions, hooks, write policies, or quotas.

| Key | Default | Meaning |
| --- | --- | --- |
| `checkpoint_name` | `"Ruvi harness"` | Author and committer name on harness checkpoints |
| `checkpoint_email` | `"ruvi-harness@localhost"` | Author and committer email on harness checkpoints |
| `checkpoint_message` | `"Checkpoint"` | Default commit message when `:Harness checkpoint {id}` omits one |
| `write_policy` | `"review"` | Post-turn edit policy: `"review"` (worktree), `"auto_apply"`, or `"direct"` (auto-isolates into worktrees when 2+ agents share a repo; [`docs/decisions/0001-opt-in-write-policy.md`](./docs/decisions/0001-opt-in-write-policy.md)) |
| `on_quota_exhausted` | `"ask"` | Quota exhaustion action: `"ask"` (freeze & prompt user), `"wait"` (freeze & retry same provider keeping KV-cache), or `"fallback"` (hand off via `TaskCapsule` to `fallback_agents`) |
| `fallback_agents` | `[]` | Ordered fallback agent ids (from `[plugin.ruvi-harness.config.agents.<id>]`) when `on_quota_exhausted = "fallback"`. The old name `fallback_backends` is refused with an error naming this one |
| `max_global_agents` | `4` | Global concurrent agent limit across all projects |
| `max_global_commands` | `4` | Global concurrent Zone C console command limit across all projects |
| `max_disk_bytes` | `10737418240` | Aggregate disk cap (bytes) before refusing new agent work |
| `max_session_tokens` | `2000000` | Global session token circuit-breaker cap, over all agents (per-agent caps are under [Agents](#agents)). Once reached, no new agent starts and running agents refuse new prompts until the daemon restarts; the turn that reaches it still finishes |
| `max_session_cost_micros` | `25000000` | Global session cost cap in USD microdollars ($25.00), over all agents |
| `max_finished_worktrees` | `8` | Clean, merged, unlocked finished worktrees kept per repository |

Unknown keys, wrong types, or a malformed `[plugin.ruvi-harness]` section make `ruvi-harnessd` refuse to start with an error naming the problem: this file is trusted policy, so it never silently falls back to defaults.

### Agents

`:Harness start {agent}` launches the agent named in `[plugin.ruvi-harness.config.agents.<id>]` ([decisions 0003](./docs/decisions/0003-agent-launch-and-login.md) and [0006](./docs/decisions/0006-agents-installed-by-ruvi.md)). Install Claude Code, then list the agent:

```toml
# Ruvi downloads the driver's release on `ruvi --sync` (or `:Packages`),
# checks its SHA-256 and pins it in packages.lock.
[plugin.ruvi-harness.config.agents.claude]
kind    = "driver"
url     = "https://github.com/Rue0612/ruvi-harness-claude-driver"
version = "0.1"
```

Only the agents you list are downloaded. The driver brings its own defaults for `egress_hosts`, `env`, `tool_paths` and `home_files` (the Claude driver allows `api.anthropic.com`, lets the agent run `claude` from `~/.local/share/claude` and mounts your Claude login read-only); any of these keys you write replaces that default whole. Two more examples:

```toml
# API key: the proxy adds the header, the agent never sees the key.
[plugin.ruvi-harness.config.agents.claude-api]
kind         = "driver"
url          = "https://github.com/Rue0612/ruvi-harness-claude-driver"
version      = "0.1"
home_files   = []
env          = { ANTHROPIC_BASE_URL = "http://api.anthropic.com", ANTHROPIC_API_KEY = "placeholder" }
inject       = [{ host = "api.anthropic.com", header = "x-api-key", value_file = "~/.config/ruvi/anthropic-key" }]

# A driver you build yourself: name it by path and write every setting.
[plugin.ruvi-harness.config.agents.my-agent]
kind         = "acp"
command      = ["~/.local/bin/my-agent", "--acp"]
egress_hosts = ["api.example.com"]
```

| Key | Default | Meaning |
| --- | --- | --- |
| `kind` | required | Stdio protocol: `"driver"` (`ruvi-harness-driver` v1) or `"acp"` (ACP v1) |
| `url` | — | Repository of a driver Ruvi installs from its releases; needs `version`. Exclusive with `command` |
| `version` | — | Release requirement, like a plugin's `version` (`"0.1"` takes any 0.1.x) |
| `args` | `[]` | Arguments after the installed driver (with `url` only) |
| `command` | — | Program and arguments of a driver you build yourself, run inside Zone A; a leading `~/` means your home directory. Exclusive with `url` |
| `egress_hosts` | driver's, else `[]` | Hosts the agent may reach through its egress proxy (port 443) |
| `env` | driver's, else `{}` | Plain variables for the agent, which can read them, so never secrets. `HOME`, `PATH`, `TMPDIR`, `GIT_CONFIG_GLOBAL` and the proxy variables are reserved |
| `tool_paths` | driver's, else `[]` | Extra host directories the agent may read and execute |
| `home_files` | driver's, else `[]` | `{ source, target, copy = false }`: host file placed at `target` in the agent's private home, mounted read-only unless `copy = true` |
| `inject` | `[]` | `{ host, header, value_file }`: header the proxy adds on a credential host, value read from the file at start; `host` must be in `egress_hosts` |
| `turn_timeout_secs` | `1800` | Wall-clock limit of one prompt turn |
| `permission_timeout_secs` | `300` | How long the daemon waits for your answer when the agent asks to run a tool; no answer denies it |
| `max_session_cost_micros` | no cap | Most **each running agent** may spend, in USD microdollars (`5000000` is $5.00). Only your config sets it, never the driver |
| `max_session_tokens` | no cap | Most tokens each running agent may spend. Refused on `kind = "acp"`, which reports no token counts |

### Spend caps

Set a cap per agent and keep the global one as the ceiling over all of them ([decision 0008](./docs/decisions/0008-per-agent-spend-cap.md)):

```toml
[plugin.ruvi-harness.config.agents.claude]
max_session_cost_micros = 5000000   # $5.00 for each claude-N
```

- `claude-1` and `claude-2` each get the whole amount. Stopping an agent and starting another gives a fresh budget, so only the global `max_session_*` keys bound the total.
- The turn that reaches a cap finishes and says so. The agent stays, with its worktree, and takes no more prompts; other agents are unaffected. To continue, start a new agent, or raise the cap and restart the daemon.
- The cap is only as good as what the agent reports. An agent with a cap whose turn ends without the capped figure takes no more prompts. An agent without a cap that reports nothing keeps working, and each answer says the global cap is not counting it.
- Cost is the better main cap: token counts include cache reads, which grow quickly. Claude Code's cost is its own estimate, not your bill, and needs driver 0.1.2 or later (earlier ones over-count).
- This guards against runaway spend, **not against a hostile agent**, which could report less than it used, and a single long turn can pass the cap. Set a hard limit in your provider account.

If the driver is not installed, or was installed from another `url`, `:Harness start` says to run `ruvi --sync`. The old `[plugin.ruvi-harness.config.backends.<id>]` header is refused with an error naming the new one.

## Security Model

Built around a **zero-trust "virus model"** across three isolated OS zones (see [`ARCHITECTURE.md`](./ARCHITECTURE.md) §3 and §7):

- **Zone A (Agents & External Drivers):** Top-level `bwrap --unshare-all` (without `--share-net`) + Landlock with writable access restricted to the assigned worktree and temporary directory. Network access uses a local loopback bridge (`LoopbackNetBridge`) that the sandbox trampoline runs inside the zone: it binds a loopback port before Landlock applies, Landlock then lets the agent connect to that one port and no other (no listening, no other TCP), and the agent finds it through `HTTP_PROXY`/`HTTPS_PROXY`. The bridge forwards exclusively to Zone B's **Egress Allowlist Proxy**, which validates hostnames with a single-parse strict ASCII parser (`EgressHost` — blocking null bytes, IP literals, userinfo smuggling, loopback/RFC1918/IMDS endpoints), checks DNS resolutions against public-routable IP ranges, and injects real API keys only proxy-side on credential hosts: the agent sends plain `http://` with a placeholder, and the proxy re-originates the request over verified TLS on port 443, replacing the placeholder with the real key ([decision 0002](./docs/decisions/0002-credential-hosts-tls-origination.md)). A Claude subscription is the exception: the unmodified `claude` logs in itself and reads its own credential file through a read-only mount, because the harness may not store or intermediate a Claude.ai login ([decision 0003](./docs/decisions/0003-agent-launch-and-login.md)). Each agent gets a private `HOME`, its own proxy and a global quota lease.
- **Zone B (`ruvi-harnessd` Supervisor TCB):** Binds zero TCP ports by default — listens only on a `0700` directory / `0600` Unix domain socket (`daemon.sock`) authenticated via kernel `SO_PEERCRED` same-UID checks. Resolves worktree Git directories from canonical repository records (never trusting worktree `.git` files) and invokes Git with `GIT_CONFIG_GLOBAL=/dev/null` and hooks disabled. Enforces crash-safe worktree locks (`pid` detection on startup), size/symlink-bounded `.worktreeinclude` copy, and `confine_path` component-wise symlink verification.
- **Zone C (Offline Console Sandbox):** Executes Tier 1 allowlisted build/test commands inside top-level `bwrap --unshare-all` with **zero network (no TCP/UDP/DNS)**, fresh PID/IPC namespaces, `--die-with-parent`, pre-mounted read-only overlays over missing config/hook paths, honeypot canary `.env` tokens (any outbound leak trips the proxy canary kill-switch), `rlimit` caps, and hard timeouts with full process-tree kill. Tier 0 operations stay in pure Rust without spawning a shell, Tier 2 requires explicit `ui/confirm` approval, and Plan mode omits write tools from active schemas. An agent's ask to run a tool (`driver/request_permission`, ACP `session/request_permission`) reaches you as Ruvi's choice dialog, one ask at a time; Plan mode, no answer in time or a closed connection denies it, and "allow always" is never chosen ([decision 0004](./docs/decisions/0004-tool-permission-asks.md)).

## Development & Verification

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked --document-private-items
cargo test --workspace --locked
cargo test -p collective --locked
cargo deny --locked check
cargo build --workspace --release --locked
```

Real multi-process and kernel isolation integration tests live in:

- [`crates/ruvi-harness-sandbox/tests/bwrap_zones.rs`](./crates/ruvi-harness-sandbox/tests/bwrap_zones.rs) (`bwrap --unshare-all` Zone A/C network blocks, the Zone A proxy relay, canary `.env`, timeout kill-tree, empty RO overlays)
- [`crates/ruvi-harness-sandbox/tests/landlock_trampoline.rs`](./crates/ruvi-harness-sandbox/tests/landlock_trampoline.rs)
- [`crates/ruvi-harness/tests/agent_sandbox.rs`](./crates/ruvi-harness/tests/agent_sandbox.rs)
- [`crates/ruvi-harness/tests/daemon_ipc.rs`](./crates/ruvi-harness/tests/daemon_ipc.rs) (`daemon.sock` end-to-end thin plugin <-> `ruvi-harnessd` + Landlock)
- [`crates/ruvi-harnessd/tests/agent_zone_a.rs`](./crates/ruvi-harnessd/tests/agent_zone_a.rs) (`agent/start`, `prompt`, `cancel` and `stop` with a driver inside a real Zone A: worktree cwd, read-only login file, proxy relay, no host files, cleanup)
- [`crates/ruvi-harnessd/tests/backend_protocols.rs`](./crates/ruvi-harnessd/tests/backend_protocols.rs) (ACP v1, `ruvi-harness-driver` v1, fail-closed permission denial, `4 MiB` cap, batch rejection, timeout)
- [`crates/ruvi-harness/tests/file_size_limits.rs`](./crates/ruvi-harness/tests/file_size_limits.rs) (500-line `.rs` file gate)

## Transparency & Sponsorship

`ruvi-harness` is built the same way as Ruvi: AI-assisted, guided by ADRs, `#![forbid(unsafe_code)]`, small auditable files (≤ 500 lines), and real multi-process tests.

If Ruvi or its ecosystem saves you time, consider supporting development via **[GitHub Sponsors](https://github.com/sponsors/Rue0612)** — sponsorships go directly toward covering API/AI costs used to build and test the editor and its plugins.

[![Sponsor @Rue0612 on GitHub Sponsors](https://img.shields.io/badge/Sponsor-%40Rue0612-ea4aaa?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/Rue0612)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
