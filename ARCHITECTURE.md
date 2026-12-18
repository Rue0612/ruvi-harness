# `ruvi-harness` Architecture Specification

This document is the canonical local architecture specification for `ruvi-harness`. It synthesizes and stays aligned with the cross-repository architectural decisions recorded in [`Rue0612/ruvi`](https://github.com/Rue0612/ruvi):

- [`docs/harness-architecture.md`](https://github.com/Rue0612/ruvi/blob/main/docs/harness-architecture.md) & [`docs/harness-review-guide.md`](https://github.com/Rue0612/ruvi/blob/main/docs/harness-review-guide.md)
- [ADR 0005](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0005-agent-worktrees.md) (Agent worktrees) & [ADR 0006](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0006-no-native-windows-sandbox.md) (Fail-closed sandbox platform policy)
- [ADR 0008](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0008-ai-harness-plugin.md) (External harness plugin owning worktrees and agents) & [ADR 0009](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0009-bubblewrap-over-landlock.md) (Bubblewrap + Landlock)
- [ADR 0010](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0010-reusable-ui-components.md) (Frontend-agnostic reusable UI state)
- [ADR 0012](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0012-external-harness-drivers.md) (Native ACP + thin JSON-RPC `ruvi-harness-driver` protocol)
- [ADR 0013](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0013-plugin-api-v1-finalization.md) (Plugin API v1 security boundaries, `review/*`, `ui/flow/*`, `ui/confirm`, `tab/open`)
- [ADR 0014](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0014-plugins-ship-prebuilt-executables.md) (Prebuilt release binaries with `SHA256SUMS`; no `run.build`)
- [ADR 0015](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0015-harness-daemon-and-zero-trust-zones.md) (User-level `ruvi-harnessd`, zero-trust three-zone sandbox, N:N `Task ↔ Repository`)
- [ADR 0016](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0016-portable-task-capsule-and-shared-caches.md) (Portable `TaskCapsule`, `QuotaExhausted` continuity, shared local caches via MCP)
- [ADR 0017](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0017-bio-temporal-ast-memory-and-collective-crate.md) (Bio-Temporal AST Memory, zero-token cartography, collective versioning, standalone `collective` crate)
- [ADR 0027](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0027-memory-engine-trust-storage-and-l0.md) (Memory engine: trust, storage, anchors, L0 under external agents; supersedes the memory part of 0017)
- [ADR 0018](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0018-interactive-flow-map-layers.md) (Interactive layered maps and focus-neighborhood dimming in `ui/flow`)

Local harness-specific decisions are recorded in [`docs/decisions/`](./docs/decisions/README.md).

---

## 1. Design Goals & Engineering Invariants

Engineering invariants (Rust 2024, `forbid(unsafe_code)`, `clippy::pedantic`, zero CVEs, zero npm, zero telemetry, small files, fail-closed sandboxing, zero impact on Ruvi's `< 15 ms` cold start) are the rules in `AGENTS.md`; distribution is §8.

### Core Capabilities

1. **Maximum token efficiency for coding:** AST-first progressive reads, hash-based `UNCHANGED` skips, anchored surgical edits, deterministic pre-LLM verification, structured tool output compaction, strict KV-cache prefix discipline, and per-task token telemetry + budget circuit-breakers.
2. **Zero-token code cartography & minimal-token explanation:** local Rust indexing (`syn` in a confined helper + the git CLI over a harness-owned shim repo + Ruvi's LSP diagnostics; see `docs/cartography-design.md`) generates call graphs, architectural diffs, blast radius, and 5-cohort walkthroughs in `ui/flow` at **0 LLM tokens**; on-demand LLM explanations are pointer-only and cached by AST hash.
3. **Real-time multi-tasking under collision ("Collective"):** ephemeral Git tree snapshots, hybrid AST symbol coordination (auto-sync MVCC on disjoint symbols at turn boundaries + Soft Lease alerts on colliding symbols + optional Fork & Reconcile), and a graph-filtered shared Blackboard.
4. **Zero-trust ("virus model") sandboxing:** assume every agent, driver, repository script, and console command may be malicious; enforce unbypassable global quotas across projects/sessions, strict 3-zone OS isolation, offline zero-secret console execution, egress allowlist proxy, and secret/canary kill-switches.
5. **Multi-harness & provider-continuity portability:** unified `AgentBackend` supporting native ACP + out-of-tree `ruvi-harness-driver` drivers (`ruvi-antigravity`, `ruvi-claude`, `ruvi-opencode`), plus portable `TaskCapsule` + embedded MCP sharing all local caches with standalone tools whenever an agent hits quota limits.

---

## 2. Five-Crate Acyclic Workspace

```mermaid
flowchart TD
    COLL["collective (lib + standalone CLI/MCP bin · ZERO Ruvi or LLM deps · extractable)"]
    SBX["ruvi-harness-sandbox (lib · top-level bwrap+Landlock · Egress Proxy · Canary/Secret Guard · Tier 0/1/2)"]
    DAEMON["ruvi-harnessd (bin + lib · User Supervisor · Global Quotas · N:N Task-Repo · ACP/Drivers · Remote Transport)"]
    PLUGIN["ruvi-harness (bin · Thin Ruvi Plugin · JSON-RPC to Ruvi <-> daemon.sock)"]
    INDEXER["ruvi-harness-indexer (bin · confined syn parser helper · stdin blobs -> stdout symbols)"]

    DAEMON --> COLL
    DAEMON --> SBX
    PLUGIN --> DAEMON
    PLUGIN --> SBX
    INDEXER --> COLL
    DAEMON -. "spawns confined, never links" .-> INDEXER
```

| Crate | Responsibility | Independence Boundary |
| :--- | :--- | :--- |
| **`crates/collective`** | Bio-Temporal AST Memory (L1 `TaskCapsule`, L2 Zettelkasten/FadeMem/FSFM/Zep), 0-token Code Cartography (pure indexer over `(path, blob id, bytes)`, name-resolved symbol graph, blast radius and architectural diff; parsing and git reads happen outside the crate), Ephemeral Git Trees, Hybrid MVCC/Soft-Lease engine, Blackboard & test cache, Red→Green verification helpers, standalone CLI + MCP server. | **Zero dependency** on `ruvi`, `ruvi-harnessd`, `ruvi-harness-sandbox`, or any LLM SDK. Configurable `--data-dir`. Compiles and tests standalone (`cargo test -p collective --locked`); designed for clean repository extraction (`git subtree split`) once `v1`/`v2` formats stabilize (ADR 0017). |
| **`crates/ruvi-harness-sandbox`** | Top-level `bwrap --unshare-all` + `Landlock` policy builder/launcher (Zones A & C), single-parse strict ASCII Egress Allowlist Proxy, Secret Scanner & Canary Token Kill-Switch, symlink-safe path canonicalization, Tier 0/1/2 console policy, `rlimit`/timeout/kill-tree. | Pure security crate with dedicated red-team CI tests; zero UI, daemon, or LLM logic. |
| **`crates/ruvi-harnessd`** | User-level supervisor daemon (`0700` Unix socket + `SO_PEERCRED`), global cross-project quotas, Git worktree manager, N:N `Task ↔ Repository` orchestrator, `RepoCollective` registry, unified `AgentBackend` (native ACP + `ruvi-harness-driver`), `QuotaExhausted` pause/handoff, persistent Autopilot outbox queue, Time-Travel Fork & A/B Duel, multi-tier cognitive router, embedded MCP server, opt-in authenticated remote transport, code cartography runs (confined git reader and parser helper, in-memory per-blob symbol cache). | Trusted Computing Base (Zone B) reading `~/.config/ruvi/config.toml` directly; never trusts repo-local configs. |
| **`crates/ruvi-harness`** | Thin external Ruvi plugin translating Ruvi's Plugin API v1 (`ui/flow`, `review/*`, `editor/*`, `ui/confirm`, `tab/open`) to/from `ruvi-harnessd` (and keeping `:Harness` + `sandbox-exec` compatible throughout `v0`). | Minimally privileged UI bridge — once `:Harness` migrates fully over `daemon.sock`, the Ruvi plugin needs only `ui`, `review`, `editor-read`, `project-read`, and local socket access (no `exec`, `network`, or `git-write` inside Ruvi's plugin sandbox). |
| **`crates/ruvi-harness-indexer`** | Confined Rust parser helper for code cartography ([decision 0009](./docs/decisions/0009-parser-helper-crate.md), [`cartography-design.md`](./docs/cartography-design.md) §1, §4): reads blob bytes on stdin, writes `sha256-ast1` symbol records and their raw references on stdout in the frames of `collective::cartography::wire`. | The only crate linking `syn`. Nothing depends on it; `ruvi-harnessd` runs it under `ruvi-harness-sandbox` and validates its output. CI checks that `cargo tree -p ruvi-harnessd` has no `syn`. |

Out-of-tree provider drivers (`ruvi-antigravity`, `ruvi-claude`, `ruvi-opencode`, and community drivers in any language) live in separate repositories speaking `ruvi-harness-driver` JSON-RPC over stdio (ADR 0012).

---

## 3. Zero-Trust Three-Zone Architecture & Global Quotas

```mermaid
flowchart TD
    CFG["~/.config/ruvi/config.toml (Trusted User Policy)"]

    subgraph CLIENTS["Client Surfaces (Same Protocol · Zero Telemetry)"]
        RUVI["Ruvi TUI / future ruvi-gui (thin ruvi-harness plugin)"]
        CLI["Local CLI (collective / ruvi-harness-cli)"]
        REMOTE["Remote Companion App (Opt-in: Tailscale / SSH / mTLS)"]
        EXT["External Tools (e.g., Claude Duet via MCP)"]
    end

    subgraph ZB["Zone B — ruvi-harnessd (User Supervisor · TCB · 0700 Unix Socket + SO_PEERCRED)"]
        QUOTA["Global Cross-Project Quotas + Autopilot Queue + Budget Circuit-Breaker"]
        MEM["collective: Bio-Temporal AST Memory + 0-Token Cartography + MVCC/Blackboard"]
        PROXY["Egress Allowlist Proxy (Single-parse ASCII host · Secret/Canary Kill-Switch · API Key Injection over proxy-originated TLS)"]
        POLICY["Console Policy Broker (Tier 0 / Tier 1 / Tier 2) + Pre-LLM Verification"]
    end

    subgraph ZA["Zone A — Agent / Driver (Top-level bwrap --unshare-all WITHOUT --share-net + Landlock)"]
        AG["ACP / ruvi-claude / ruvi-opencode / ruvi-antigravity + NetBridge 127.0.0.1 <-> proxy.sock"]
    end

    subgraph ZC["Zone C — Per-Command Console Sandbox (Top-level bwrap --unshare-all)"]
        CMD["ZERO NETWORK (no TCP/UDP/DNS) · ZERO SECRETS (canary .env) · Fresh PID/IPC · --die-with-parent · rlimit"]
    end

    CFG --> ZB
    RUVI <--> ZB
    CLI <--> ZB
    REMOTE <-->|"Authenticated opt-in tunnel"| ZB
    EXT <-->|"MCP stdio -> daemon.sock"| ZB
    ZB --> ZA
    ZA -->|"Allowlisted LLM domains only"| PROXY
    ZA -->|"Intercepted tool/console calls"| POLICY
    POLICY -->|"Tier 0: Native Rust"| MEM
    POLICY -->|"Tier 1: Offline sandbox"| ZC
    POLICY -->|"Tier 2 / QuotaExhausted"| RUVI
    POLICY -->|"Tier 2 / QuotaExhausted"| REMOTE
```

### Console Execution Policy (3 Tiers)

- **Tier 0 — Native Rust (Zero Shell):** `repo_map`, `read_symbol`, `read_slice`, AST/regex search, `git status/diff`, LSP diagnostics. Executed directly in Rust inside `collective` without spawning any shell.
- **Tier 1 — Offline Isolated Console (Zone C):** allowlisted build/test/format commands (`cargo check/test/clippy --offline`, `rustfmt`, `pytest`, etc.). Runs in top-level `bwrap --unshare-all` with **zero network (no TCP, no UDP, no DNS)**, **zero secrets** (sensitive `.env` keys replaced with honeypot canary tokens), fresh PID/IPC namespaces, `--die-with-parent`, read-write access strictly limited to that agent's worktree + isolated `TMPDIR`/`CARGO_TARGET_DIR`, read-only `.git` and pre-mounted read-only guards over missing config/hook paths, `rlimit` caps, and hard wall-clock timeout with full process-tree kill.
- **Tier 2 — Human-Approved Escalation:** any command outside the allowlist or needing network (such as `cargo fetch`) pauses and triggers `ui/confirm` (in Ruvi or the remote app) showing exact `argv` (never opaque `sh -c`), `cwd`, network flag, writable paths, and worst-case blast radius.

### Plan vs. Build Enforcement

Read-only Plan mode is enforced by **omitting write and mutation tools from the active tool schema**, never by prompt instructions alone.

---

## 4. Many-to-Many `Task ↔ Repository` Model & Adaptive UI

- **Decoupled Conversations & Repos:** A `Task` (topic chat + orchestrator + `TaskCapsule` + worker threads) attaches one or more explicitly user-approved repositories (creating one isolated worktree per `(task, repo)` pair). An agent can never discover or access an unattached repository.
- **Per-Repository Collective (`RepoCollective`):** Code Graph, Soft Leases, MVCC structural merge, test verification cache, and Blackboard are keyed by canonical repository identity inside `ruvi-harnessd`. Separate topic chats touching a shared repository keep isolated chat histories and KV-caches while automatically coordinating edits and sharing test caches.
- **Adaptive UI (ADR 0010 & ADR 0018):**
  - *`v1` agent chat tab (harness decision 0005):* `:Harness chat <id>` opens a new tab rooted at the agent's worktree, with a transcript and a docked input box; never a side panel or split. While `agent/prompt` runs, the daemon sends `agent/output { id, turn, kind, text }` notifications (`text`, `tool` or `status`) on the same connection. They are untrusted agent output, bounded per chunk and per turn.
  - *TUI default (Focus Mode):* one clean active task chat with compact inline worker status lines and `<CR>` drill-down into worker threads.
  - *Orchestrator Drawer / Sidebar:* on-demand switcher in TUI (or persistent sidebar/inbox in future `ruvi-gui` and remote companion apps), showing active tasks with attached repo badges, shared-repo indicators (`⇄`), attention badges (`Tier 2`, `QuotaExhausted`, `Review Ready`), and grouping by task or by repository.

---

## 5. Portable `TaskCapsule` & Quota-Exhaustion Continuity

Following ADR 0016, non-transferable server-side LLM prompt KV-caches are cleanly separated from 100% portable local state:

- **Provider KV-cache discipline:** static prompt prefixes remain strictly immutable (no dynamic timestamps, no mid-session tool shuffling), and per-provider session handles (`provider_sessions[provider_id]`) are persisted so resuming on the same provider after a rate-limit reset preserves prompt cache eligibility.
- **Portable `TaskCapsule` (0 LLM tokens):** updated deterministically on disk at each turn with original goal and constraints, `base_tree` and current ephemeral Git tree hash, structured AST symbol diff summary, progress checklist, verified build/test results and Blackboard pitfalls, active symbol pointers, and `provider_sessions`.
- **`QuotaExhausted` lifecycle:** structured quota/rate-limit signals (`retry_after`, budget reached, HTTP 429) freeze the worktree snapshot and `TaskCapsule` and follow `on_quota_exhausted = "ask" | "wait" | "fallback"` (default `"ask"`, never silently spending tokens on another paid provider).
- **Shared local caches via embedded MCP:** all drivers and external standalone tools (such as Claude Duet) share the same Code Graph, AST Explanation Cache, `(tree_hash, cmd)` Verification Cache, and Blackboard through `collective` / `ruvi-harnessd` MCP (`harness_resume_capsule`).

---

## 6. Memory: Sources and Design

The memory design (storage, trust, anchors, surprise, decay, agent access, L0
under external agents, benchmark gates) lives in
[`docs/memory-design.md`](./docs/memory-design.md) and Ruvi ADR 0027, which
supersedes the memory part of ADR 0017. Each source below was checked against
its full text on 2026-12-16; §1 of the design doc has the details.

1. **Titans: Learning to Memorize at Test Time**: Behrouz, Zhong, Mirrokni (Google Research, NeurIPS 2025, [arXiv:2501.00663](https://arxiv.org/abs/2501.00663)).
   - *Finding:* a neural memory updated at test time by a surprise signal (gradient of an associative-memory loss) with data-dependent forgetting.
   - *Use:* an analogy only. Surprise in `collective` is the information content of a daemon-observed outcome given its history.
2. **FadeMem: Biologically-Inspired Forgetting for Efficient Agent Memory**: Wei, Peng, Dong, Xie, Wang (Alibaba International Digital Commerce Group, Peking University; venue not confirmed; [arXiv:2601.18642](https://arxiv.org/abs/2601.18642)).
   - *Finding:* differential exponential decay modulated by relevance, access frequency and recency cuts storage by 45% with better multi-hop F1 than Mem0 and MemGPT, on chat benchmarks.
   - *Use:* the decay curve, over active days, with graph distance instead of embeddings; its parameters are starting points only.
3. **FSFM: A Biologically-Inspired Framework for Selective Forgetting of Agent Memory**: Gu et al. (China Mobile, preprint, [arXiv:2604.20300](https://arxiv.org/abs/2604.20300)).
   - *Finding:* a taxonomy of forgetting: passive decay, active deletion, safety-triggered, adaptive reinforcement. Its security results are not evidence about prompt injection.
   - *Use:* the taxonomy; safety-triggered forgetting is triggered only by the daemon (secret scanner, canary alert, repository detach, user command).
4. **Zep: A Temporal Knowledge Graph Architecture for Agent Memory**: Rasmussen et al. (Zep AI, [arXiv:2501.13956](https://arxiv.org/abs/2501.13956)).
   - *Finding:* a bi-temporal model (when a fact held, when the system learned or retired it); new facts invalidate contradicted ones.
   - *Use:* valid time is the git tree, checked per query from anchor hashes; transaction time is the event log.
5. **A-MEM: Agentic Memory for LLM Agents**: Xu et al. (NeurIPS 2025, [arXiv:2502.12110](https://arxiv.org/abs/2502.12110)).
   - *Finding:* Zettelkasten-style atomic notes with links beat the compared memory baselines.
   - *Use:* atomic notes linked through the code graph, not by an LLM.
6. **Compaction and caching.**
   - Free-form compaction loses artifact tracking: Factory, "Evaluating Context Compression for AI Agents" (2025, vendor-run); Anthropic, "Effective context engineering for AI agents" (2025).
   - Changing a prompt prefix invalidates the cache, and cache reads cost 0.1× base input on Anthropic: Anthropic prompt-caching docs; Cim, Topcu, Kandemir, "Break Later or Never: Prefix-Preserving Context Compaction for Coding Agents" (Research Square preprint, 2026). Clearing old tool results is itself such a change.
   - Masking old observations matches LLM summarization at half the cost: Lindenbauer et al., "The Complexity Trap" ([arXiv:2508.21433](https://arxiv.org/abs/2508.21433), DL4C at NeurIPS 2025).
   - Long inputs degrade reliability: Chroma, "Context Rot" (2025).
   - *Use:* with external agents, L0 keeps injected content byte-stable and compacts the harness's own output at the source behind resolvable handles; L1 (`TaskCapsule`) tracks artifacts deterministically; native MicroCompact waits for v3.

---

## 7. Threat Model & Real-World CVE Defenses

`ruvi-harnessd` combines the multi-provider/worktree/remote control plane of **T3 Code**, the client-server/LSP/Plan-vs-Build discipline of **OpenCode**, the KV-cache/MicroCompact rigor of **Claude Code**, and the Rust/Landlock determinism of **OpenAI Codex CLI**, while closing their documented vulnerabilities:

| Reference Harness | Adopted Strengths | Documented Flaws / CVEs Explicitly Prevented |
| :--- | :--- | :--- |
| **Claude Code** | Strict prompt-cache prefix engineering; 3-tier compaction (*MicroCompact* before Full Compact); worktree checkpoints. | • **SOCKS5 null-byte hostname allowlist bypass (v2.0.24–2.1.89, Apr 2026):** prevented by a single-parse strict ASCII domain validator (`EgressHost`) rejecting `\0`, control chars, IP literals, userinfo, and loopback/local hosts.<br>• **CVE-2026-25725 (missing `.claude/settings.json` creation inside `bwrap`):** prevented by pre-mounting empty read-only overlays over absent hook/config paths and forbidding repo-local permission escalation.<br>• **CVE-2025-59536 / CVE-2026-21852 (repo hooks/MCP RCE & auto-memory poisoning):** prevented by provenance quarantine and FSFM safety-triggered forgetting. |
| **OpenAI Codex CLI** | Pure Rust core (`arg0` multi-tool); OS-enforced offline sandbox (Landlock/Seatbelt); deterministic structured patching (`apply_patch`); `AGENTS.md`. | • **"Overpatch" (fixed in v0.149.0):** path/symlink validation widened write scope to `/`. Prevented by strict component-wise canonicalization, symlink-escape rejection, and relying on kernel `bwrap + Landlock` as the hard boundary.<br>• **"Heapjack" (V8 shared heap token leak):** prevented by pure Rust `#![forbid(unsafe_code)]` with process separation across Zones A/B/C (zero JS runtime). |
| **OpenCode** | Decoupled client-server daemon (TUI/Web/Desktop/IDE/SDK); native LSP integration; Plan vs. Build enforced by omitting write tools from schema; ACP + local Ollama support. | • Weak default OS containment (`--auto` exposes the host unless externally containerized) → mandatory top-level `bwrap + Landlock`.<br>• Provider-cache fragmentation and release bloat → thin out-of-tree drivers (ADR 0012) and 500-line file limits. |
| **T3 Code** | Multi-provider control plane over user's existing CLIs/subscriptions; parallel Git worktrees; resilient persistent outbox queue; multi-surface & Tailscale remote access. | • Host-privilege orchestrator (`SECURITY.md`: upstream CLI sandbox escape exposes host) → `ruvi-harnessd` wraps **every** agent/driver in its own top-level `bwrap + Landlock`.<br>• Telemetry backlash → **zero telemetry**.<br>• No shared semantic cache or portable capsule across providers → `TaskCapsule` + shared local caches via MCP. |

---

## 8. Distribution & Release Model

Prebuilt release executables with `SHA256SUMS`, never built on install (ADR 0014): see README, "Quick Start & Prebuilt Releases".
