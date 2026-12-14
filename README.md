# ruvi-harness

[![CI](https://img.shields.io/github/actions/workflow/status/Rue0612/ruvi-harness/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/Rue0612/ruvi-harness/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square)](./Cargo.toml)
[![GitHub Stars](https://img.shields.io/github/stars/Rue0612/ruvi-harness?style=flat-square&logo=github&label=Stars)](https://github.com/Rue0612/ruvi-harness/stargazers)
[![GitHub Sponsors](https://img.shields.io/github/sponsors/Rue0612?style=flat-square&logo=githubsponsors&logoColor=white&color=ea4aaa&label=Sponsor)](https://github.com/sponsors/Rue0612)

The first-party zero-trust AI coding harness for [Ruvi](https://github.com/Rue0612/ruvi): **one git worktree and branch per AI agent**, **checkpoint commits made by the harness, not the agent**, **OS-enforced sandboxing**, and a **4-crate acyclic architecture** built for portable `TaskCapsule` handoffs and bio-temporal collective memory.

> **Early stage (`v0` in progress):** `ruvi-harness` is under active development — expect rough edges and breaking changes.
>
> Today it ships the 4-crate workspace foundation, `:Agent` worktree management, real Linux Landlock sandboxing, `ruvi-harnessd`'s `0700` + `SO_PEERCRED` Unix socket foundation, and `collective`'s standalone `TaskCapsule` + MCP stub. See [`ARCHITECTURE.md`](./ARCHITECTURE.md) and [`TASKS.md`](./TASKS.md) for the full `v0` → `v3` plan (aligned with Ruvi ADRs `0008`, `0012`–`0018`).

![Demo GIF: :Agent new creates worktrees for two agents, an edit in claude-1's worktree is checkpointed onto its branch, and the project's own hello.py stays untouched](./docs/demo.gif)

## Workspace Architecture

`ruvi-harness` is organized as an acyclic 4-crate Rust 2024 workspace (see [`ARCHITECTURE.md`](./ARCHITECTURE.md)):

| Crate | Kind | Role |
| :--- | :--- | :--- |
| [`crates/collective`](./crates/collective) | lib + bin | Standalone bio-temporal AST memory, `TaskCapsule` store, 0-token code cartography, and MCP CLI (`--data-dir`). **Zero dependency** on `ruvi`, `ruvi-harnessd`, or LLM SDKs. |
| [`crates/ruvi-harness-sandbox`](./crates/ruvi-harness-sandbox) | lib | Pure OS sandbox & security policy crate: Landlock trampoline (base for top-level `bwrap + Landlock`), strict ASCII `EgressHost` validator, canary/secret guards, and Zone A/C Tier 0/1/2 policy types. |
| [`crates/ruvi-harnessd`](./crates/ruvi-harnessd) | lib + bin | User-level supervisor daemon (Zone B): `0700` Unix socket + `SO_PEERCRED`, global cross-project quotas, Git worktree manager, and upcoming N:N `Task ↔ Repository` + ACP/driver orchestrator. |
| [`crates/ruvi-harness`](./crates/ruvi-harness) | lib + bin | Thin Ruvi external plugin translating Ruvi Plugin API v1 (`:Agent`, `ui/flow`, `review/*`, `tab/open`) and exposing the `sandbox-exec` trampoline. |

## Why ruvi-harness?

Several agents changing one checkout step on each other, and an agent that can run commands can change anything you can. `ruvi-harness` keeps every agent in its own lane:

- **A worktree per agent:** `:Agent new claude` makes `ruvi/agent/claude-1`, checked out outside your project, so your checkout, the file tree, the picker, and project search never see an agent's half-done work.
- **The harness commits, the agent does not:** checkpoints are made by the harness on the agent's branch. An agent can read the repository's history but cannot commit, move a branch, or touch `.git`.
- **Fail-closed sandboxes:** agents are confined with Landlock (expanding in `v0` to top-level `bwrap --unshare-all` + Landlock across Zones A & C with an anti-null-byte egress proxy and canary kill-switch). If the kernel cannot enforce the sandbox, the agent refuses to start.
- **No work lost by accident:** `:Agent remove` refuses while a worktree has uncommitted changes or its branch has commits your current branch lacks.
- **Git is the source of truth:** the harness reads `git worktree list` and the `ruvi/agent/*` branches. Repository hooks and `core.fsmonitor` programs never run when it calls git.
- **Zero telemetry:** 100% local by default, dual-licensed MIT OR Apache-2.0, `#![forbid(unsafe_code)]`, zero npm.

## Commands

| Command | What it does |
| --- | --- |
| `:Agent new {name}` | Creates a worktree on a new branch `ruvi/agent/{name}-{n}`, from your current `HEAD`. `{n}` is the smallest free number. Names use `a-z`, `0-9` and `-` (at most 32 characters). |
| `:Agent list` (or `:Agent`) | Lists the agents of this repository. One whose worktree folder was deleted by hand shows as "worktree gone, branch kept". |
| `:Agent open {id}` | Opens the worktree in a new tab. |
| `:Agent checkpoint {id} [message]` | Commits everything in the worktree (new files too) to its branch. |
| `:Agent remove {id}` | Removes the worktree and its branch, only if no work would be lost. |
| `:Agent discard {id}` | Removes them and throws away uncommitted changes and unmerged commits. |

Each command runs in the background; the result shows on Ruvi's command line.

Ruvi's plugin sandbox lets the harness create branches but never delete one (git rewrites `.git/packed-refs` for that, and that file stays read-only). After `:Agent remove` inside Ruvi's sandbox, the harness tells you to run `git branch -D ruvi/agent/{id}` yourself until `:Agent` routes through `ruvi-harnessd`.

## Quick Start

Add the plugin to `~/.config/ruvi/config.toml`:

```toml
[[plugin]]
name    = "ruvi-harness"
url     = "https://github.com/Rue0612/ruvi-harness"
version = "0.1"
allow   = ["ui", "exec", "git-write"]
```

Then run `ruvi --sync` (or use `:Packages`). Tagged releases ship prebuilt platform executables verified by `SHA256SUMS` and pinned in `packages.lock` (Ruvi ADR 0014; Ruvi never builds plugins on install).

For a developer checkout pinned by `rev`, build locally with Rust 1.89 or newer:

```sh
cd ~/.local/share/ruvi/plugins/ruvi-harness/source
cargo build --workspace --release --locked
```

Requirements: `git` 2.31 or newer in `PATH`, and a project with at least one commit. Agent sandboxes need Linux 5.13 or newer with Landlock enabled; on macOS and Windows (outside WSL) worktrees and checkpoints work, but no agent is started without its sandbox.

## Configuration

Every key is optional; put them in a `[plugin.config]` table right after the plugin's `[[plugin]]` entry:

```toml
[plugin.config]
checkpoint_name    = "Ruvi harness"
checkpoint_email   = "ruvi-harness@localhost"
checkpoint_message = "Checkpoint"
```

| Key | Default | Meaning |
| --- | --- | --- |
| `checkpoint_name` | `"Ruvi harness"` | Author and committer name of checkpoint commits |
| `checkpoint_email` | `"ruvi-harness@localhost"` | Author and committer email of checkpoint commits |
| `checkpoint_message` | `"Checkpoint"` | Message of `:Agent checkpoint {id}` without a message |

An unknown key or a wrong type is reported once when the plugin starts, and the defaults are used.

Worktrees live in the plugin's data directory, readable only by you:

```
~/.local/share/ruvi/plugin-data/ruvi-harness/worktrees/<project>-<hash>/<id>
```

## Security Model

What a confined agent can and cannot do today (see [`ARCHITECTURE.md`](./ARCHITECTURE.md) §3 and §7 for the full three-zone zero-trust model and CVE defenses):

| | Agent |
| --- | --- |
| Its own worktree | read, write, run programs |
| Its own temporary directory (`TMPDIR`) | read, write |
| The shared `.git` (history, other branches) | read only: no commits, no branch changes, no hooks or config |
| Your project checkout and other agents' worktrees | nothing |
| System directories, `PATH`, `~/.cargo`, `~/.rustup` | read and run |
| Your home directory, keys, other files | nothing |
| Network | only when the harness allows it for that agent |

- The sandbox is applied by `ruvi-harness sandbox-exec` (and `ruvi-harnessd sandbox-exec`), which restricts itself with Landlock and then `exec`s the agent so the rules cannot be lifted. Core dumps are disabled.
- If the kernel enforces no Landlock rules, the agent does not start. It never runs unconfined by surprise.
- The harness never trusts the `.git` file inside a worktree (the agent can rewrite it): it resolves each worktree's git directory from the repository's own records and passes it to git explicitly.
- Every git the harness starts reads no global git config and runs no hooks or `core.fsmonitor` program.

## Development & Verification

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p collective --locked
cargo deny --locked check
cargo build --workspace --release --locked
```

Real Linux Landlock integration tests live in [`crates/ruvi-harness-sandbox/tests/landlock_trampoline.rs`](./crates/ruvi-harness-sandbox/tests/landlock_trampoline.rs) and [`crates/ruvi-harness/tests/agent_sandbox.rs`](./crates/ruvi-harness/tests/agent_sandbox.rs) (skipping cleanly on kernels without Landlock).

## Transparency & Sponsorship

`ruvi-harness` is built the same way as Ruvi: AI-assisted, guided by ADRs, `#![forbid(unsafe_code)]`, small auditable files (≤500 lines), and tests that run the real binaries.

If Ruvi or its ecosystem saves you time, consider supporting development via **[GitHub Sponsors](https://github.com/sponsors/Rue0612)** — sponsorships go directly toward covering API/AI costs used to build and test the editor and its plugins.

[![Sponsor @Rue0612 on GitHub Sponsors](https://img.shields.io/badge/Sponsor-%40Rue0612-ea4aaa?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/Rue0612)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
