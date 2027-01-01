# Ruvi Harness Architecture

Local decisions are in [`docs/decisions/`](./docs/decisions/README.md). These [Ruvi decisions](https://github.com/Rue0612/ruvi/tree/main/docs/decisions) apply here too: 0005, 0006, 0008, 0009, 0010, 0012 to 0018, 0022, 0025, 0027 and 0031.

## 1. Goals

1. **Few tokens:** compact tool output, checks before the model runs, a stable prompt prefix and spend caps.
2. **Code maps at 0 tokens:** a local Rust index draws call graphs, blast radius and walkthroughs. A model runs only when you ask for an explanation.
3. **Agents that don't collide:** one worktree each today, teams on one map next ([decision 0013](./docs/decisions/0013-collective.md)).
4. **Zero trust:** agents, drivers, repositories and commands may all be malicious.
5. **Any provider,** through a driver in its own repository. ACP agents don't start ([0017](./docs/decisions/0017-no-acp-agents.md)). A `TaskCapsule` carries the task from one to another.

## 2. Crates

| Crate | Does | Limits |
|---|---|---|
| `collective` | Task capsules, memory, code graph, output compaction, standalone CLI and MCP server | No Ruvi, no LLM SDK, no Git, no parser. Can move to its own repository later |
| `ruvi-harness-sandbox` | Requests to Ruvi's service for sandboxes, egress proxy, secret scanner, canaries, console policy | Security only |
| `ruvi-harnessd` | The daemon, one per user: quotas, worktrees, agents, reviews, cartography | Trusted. Reads only `~/.config/ruvi/config.toml` |
| `ruvi-harness` | The Ruvi plugin: turns `:harness` into daemon requests, and tells the other open Ruvis its teams, goals and what its agents do ([0085](./docs/decisions/0085-open-ruvis-tell-each-other.md), [0143](./docs/decisions/0143-open-ruvis-tell-their-teams.md)) | No `exec`, `network` or `git-write` |
| `ruvi-harness-indexer` | Parses Rust in a sandbox, stdin to stdout | The only crate that links `syn`. CI checks it |

```mermaid
flowchart LR
    ruvi-harness --> ruvi-harnessd
    ruvi-harness --> ruvi-harness-sandbox
    ruvi-harnessd --> ruvi-harness-sandbox
    ruvi-harnessd --> collective
    ruvi-harness-indexer --> collective
    ruvi-harnessd -. runs, never links .-> ruvi-harness-indexer
```

## 3. Three zones

| Zone | Runs | Can reach |
|---|---|---|
| **A** | Agents and drivers | Its worktree, a read-only private home ([0016](./docs/decisions/0016-read-only-agent-home.md)) with the settings its driver fixes ([0028](./docs/decisions/0028-files-the-driver-fixes.md)), a temp directory, and the egress proxy |
| **B** | `ruvi-harnessd`, trusted | No TCP port. Clients come through Ruvi's service, which checks that they are the same user and passes the open connection ([0082](./docs/decisions/0082-ruvi-lets-the-clients-in.md)). Only Ruvi starts it, in a sandbox of its own |
| **C** | One console command, or a tool you added ([0114](./docs/decisions/0114-tools-you-add-speak-mcp.md)) | Its worktree and build directory. No network, no API key or login, and the values of `.env` and `.envrc` hidden |

- Ruvi's service makes zones A and C, and every other sandbox, when the harness asks for it: bubblewrap, Landlock and a system call filter ([0011](./docs/decisions/0011-zone-system-call-filter.md), [0083](./docs/decisions/0083-ruvi-makes-every-sandbox.md)). None has more than the harness itself. If any can't be enforced, nothing runs.
- Every sandbox, the helpers' too, is a plain request to one place in `ruvi-harness-sandbox`, and tests record exactly what each one lets through ([0079](./docs/decisions/0079-one-place-asks-for-sandboxes.md)).
- **Egress:** the proxy allows each agent only the `sites` in its table, and goes out only through Ruvi's filter, which opens the same sites to the harness ([decision 0087](./docs/decisions/0087-only-the-sites-you-list.md)). It adds API keys itself ([decision 0002](./docs/decisions/0002-credential-hosts-tls-origination.md)). A request that gets a key must be a plain model conversation ([decision 0014](./docs/decisions/0014-credential-host-request-rules.md)).
- **Secrets going out:** the proxy checks the requests it can read, and one that carries a secret stops the agent or cancels its turn. It reads every request to a host with an API key in `inject`, because it opens the TLS connection itself, and any request that isn't encrypted. An agent with its own login, such as a Claude subscription, opens an encrypted tunnel to its provider. There, as with any other listed host over HTTPS, the proxy sees the host and not the content, so the check doesn't apply. What protects you then is that the values of `.env` and `.envrc` are hidden ([0064](./docs/decisions/0064-an-agent-sees-no-env-value.md), [0066](./docs/decisions/0066-an-agent-sees-nothing-of-envrc.md)), that only the listed hosts can be reached, and that commands have no network.
- **Git:** in zones A and C a worktree's `.git` is read-only and holds only the version the agent started from and its checkpoints ([0018](./docs/decisions/0018-git-directory-per-agent.md)). The agents' branches and commits are in a repository of the harness's own, one for each project, and the daemon writes nothing in the project's `.git` ([0084](./docs/decisions/0084-a-repository-of-the-harness.md)). A Git that is killed halfway leaves no worktree that looks whole ([0080](./docs/decisions/0080-git-writes-only-its-data.md)). One that waits for something that never comes is stopped ([0141](./docs/decisions/0141-git-ends-in-time.md)).
- **Sockets** work at paths of any length, in the same private directories ([0025](./docs/decisions/0025-sockets-at-long-paths.md)).
- **Zone C:** a command that builds or runs programs has a `/tmp` and a loopback of its own, which end with it ([0088](./docs/decisions/0088-a-command-has-its-own-tmp.md)). Missing config and hook paths are covered by empty read-only files, and CPU, memory and time are limited. A timeout kills the whole process tree.
- **Quotas** (agents, commands, disk, tokens, cost) count across all projects, also with one daemon for each project ([0081](./docs/decisions/0081-one-service-for-each-project.md)). Tokens and cost count for each day, on disk.
- **One daemon** runs for each data directory. It ends without cutting an agent when another version takes its place, and by itself, with `--exit-when-unused`, once no Ruvi is open and nothing is at work ([0074](./docs/decisions/0074-one-daemon-that-ends-cleanly.md)).

Console commands have three tiers:

- **Tier 0:** built into the daemon, no shell. For example diagnostics.
- **Tier 1:** allowlisted offline commands, in Zone C: `cargo check`, `test`, `clippy`, `fmt`, read-only Git, `pytest`.
- **Tier 2:** anything else, including the network. It needs your approval, which shows the exact command. No tool of an agent gets here ([0089](./docs/decisions/0089-no-shell-tool.md)).

Besides these, agents can run the exact commands you allowed in a project, in Zone C ([0101](./docs/decisions/0101-commands-you-allow-are-exact.md)). They ask for one with `request_access`, in words that only you read, and you write it ([0102](./docs/decisions/0102-an-agent-asks-for-a-command.md)). When a file of one changed, it stops and you read the change ([0112](./docs/decisions/0112-you-see-and-remove-what-you-allowed.md)).

Plan mode is read-only because the daemon refuses to write, not because a prompt says so.

## 4. Tasks and repositories

- A task has a chat, a `TaskCapsule` and one or more repositories you approved, with one worktree for each. An agent can't find any other repository.
- Agents on the same repository will share its code graph, test cache and notes, keyed by the repository (v2). Chats stay separate.
- `:harness` opens the project's one chat. Its agent only reads, in a sandbox that can't write to its worktree, and runs only while it answers. The provider's conversation starts again after a pause or when it is big, from text that code writes ([0110](./docs/decisions/0110-one-chat-for-each-project.md)).
- `:HarnessNew` opens the start screen for a separate agent: the text you write starts it and is its first message ([0022](./docs/decisions/0022-start-screen.md)).
- Each chat is a tab with an input box, never a side panel ([0005](./docs/decisions/0005-v1-agent-chat-tab.md), [0020](./docs/decisions/0020-chat-blocks-and-pending.md)). The daemon streams `agent/output { id, turn, kind, text }`: untrusted text with a size limit. The messages you mark reach the agent by name, never quoted ([0021](./docs/decisions/0021-marked-messages-by-name.md)).
- The daemon saves each chat and its agent's memory, and starts the agent again when you open it from `:harness chat` ([0024](./docs/decisions/0024-saved-chats.md)). A turn goes on when Ruvi closes: the daemon keeps what it says until a Ruvi has shown and saved it ([0077](./docs/decisions/0077-a-turn-outlives-its-ruvi.md)).
- A team works on an approved plan: `team/start` opens an agent for each ready task, and a hidden test judges it ([0032](./docs/decisions/0032-permanent-teams-and-stuck-agents.md)). An agent can propose a plan, which waits as a draft until you approve its exact text ([0038](./docs/decisions/0038-a-plan-waits-as-a-draft.md)). Tasks that share a contract start on stubs and are then tested together ([0036](./docs/decisions/0036-tasks-tested-together.md)). Its agents talk only with forms, never with text ([0043](./docs/decisions/0043-forms-between-agents.md)). `:Harness project` shows the teams, their goals and who works on what as open folders ([0136](./docs/decisions/0136-the-project-and-its-teams-are-open-folders.md)), and is where you read and answer a draft ([0045](./docs/decisions/0045-reading-and-answering-a-plan.md)) or edit it as text ([0046](./docs/decisions/0046-editing-a-plan-as-text.md)).
- The project's chat opens agents for what you ask in it. Each gets your message word for word, works with no chat open, and is one line there, which the daemon keeps up to date with `opened` in `agent/list` ([0117](./docs/decisions/0117-the-projects-chat-opens-agents.md)). What it asks waits with its chat, and the answer (`agent/allow`) starts its next turn ([0118](./docs/decisions/0118-an-opened-agent-waits-for-your-yes.md)). It also proposes plans for teams. When a task of one gets stuck, the daemon tells its AI once, and the text that it proposes waits for your yes, `team/use_fix` ([0139](./docs/decisions/0139-the-projects-chat-plans-teams.md)).
- The project's chat can propose notes, which wait for your yes in one line at its end. Each of its conversations starts with the titles of the notes you kept. A capsule has the ids of a chat's notes, never their text ([0157](./docs/decisions/0157-notes-in-the-projects-chat.md)).
- A message to the project's chat can be about one goal. Code tells its AI that goal's tasks, and it opens no agent for it ([0130](./docs/decisions/0130-the-projects-chat-about-one-goal.md)).
- A project can have a plan of its own, which only you write: its tasks, what each needs, who has it and which service it comes from ([0107](./docs/decisions/0107-the-plan-of-a-project.md)). The tasks of a `TASKS.md` can be offered to you for it ([0111](./docs/decisions/0111-tasks-from-a-markdown-list.md)). `:Harness project` shows it with the teams and agents, as a map, a board and a timeline ([0128](./docs/decisions/0128-one-tab-for-the-project.md)). An agent or a team can work on one of its tasks, and their chat or goal keeps the link ([0119](./docs/decisions/0119-one-list-of-tasks.md)). You choose that task on their card ([0132](./docs/decisions/0132-work-goes-in-the-plan-when-you-keep-it.md)). A task can have the number of the decision it follows, and `roadmap/decisions` lists the names and titles in `docs/decisions` ([0129](./docs/decisions/0129-decisions-beside-the-plan.md)).
- Code you accept from one agent reaches the others that run, between their steps ([0041](./docs/decisions/0041-accepted-code-reaches-running-agents.md)). Code that went to a pull request doesn't: only its own chat goes on from it, on the same pull request, and solves it there when your newest code clashes with it ([0147](./docs/decisions/0147-a-chat-goes-on-the-same-pull-request.md)).
- Every new conversation starts with your own rules and the project's `AGENTS.md` as you saved it ([0090](./docs/decisions/0090-every-conversation-starts-with-the-rules.md)).
- A call that needs your yes carries what the agent wrote right before it, as `reason`: a quote for you, which changes nothing of what a yes is for ([0131](./docs/decisions/0131-the-reason-of-a-call.md)). `p` on the map shows everything that waits in a project or a team: you mark each answer, and one key sends the marked ones ([0137](./docs/decisions/0137-one-window-for-everything-that-waits.md)).
- Later: one screen with every task, and a drawer to switch between them.

## 5. `TaskCapsule` and running out of quota

The daemon writes each chat's capsule after every turn, and only the project's chat reads them ([0110](./docs/decisions/0110-one-chat-for-each-project.md)). For now a provider that runs out just ends the turn. The design:

- A capsule is written after each turn at 0 tokens: goal, Git trees, changed files and symbols, test results and each provider's session id. It lives and goes with its chat ([0106](./docs/decisions/0106-each-chat-has-a-capsule.md)). Limits and a checklist come later.
- The prompt prefix never changes during a session, so going back to the same provider keeps its cache.
- When the plan of a provider runs out, its agents stop where they are and the user is asked once for all of them (`on_quota_exhausted = "ask"`; `wait` and `fallback` are reserved). Nothing uses paid extra usage or another provider without a yes ([decision 0075](./docs/decisions/0075-a-plan-that-ran-out-asks-once.md)).
- Other tools read capsules over MCP (`collective mcp`).

## 6. Memory

See [`docs/memory-design.md`](./docs/memory-design.md), with its sources in §1. What is built is in [`TASKS.md`](./TASKS.md) (1.3).

## 7. Threats seen in other tools

| Tool | Problem | Our defense |
|---|---|---|
| Claude Code | A null byte bypassed the SOCKS5 host allowlist (2.0.24 to 2.1.89) | One strict ASCII host parser. It refuses control characters, IPs, user info and local hosts |
| Claude Code | CVE-2026-25725: a missing `.claude/settings.json` could be created inside bubblewrap | Empty read-only files cover missing config and hook paths |
| Claude Code | CVE-2025-59536 and CVE-2026-21852: repository hooks and MCP ran code and poisoned memory | Repository config is never trusted. Notes keep their origin and can be quarantined |
| Codex CLI | "Overpatch": path checks opened writes to `/` (fixed in 0.149.0) | Paths are checked part by part, and the kernel sandbox is the real limit |
| Codex CLI | "Heapjack": tokens leaked through a shared V8 heap | No JavaScript, no `unsafe`, separate processes |
| OpenCode | `--auto` exposes the host | The sandbox is mandatory |
| OpenCode | Providers bloat releases | Drivers live in their own repositories |
| T3 Code | The orchestrator runs with the user's rights | Every agent has its own sandbox |
| T3 Code | Telemetry | None |

What we took from them: stable prompt prefixes (Claude Code), `AGENTS.md` and a Rust sandbox (Codex), client and server split and Plan mode by schema (OpenCode), one app over many providers and parallel worktrees (T3 Code).

## 8. Releases

Prebuilt binaries with `SHA256SUMS`. Nothing is built on install (Ruvi decision 0014).
