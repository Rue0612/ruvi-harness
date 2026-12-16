# `ruvi-harness` Roadmap (`v0` → `v3`)

Canonical architecture lives in [`ARCHITECTURE.md`](./ARCHITECTURE.md) and the cross-repo ADRs in [`Rue0612/ruvi/docs/decisions/`](https://github.com/Rue0612/ruvi/tree/main/docs/decisions).

Each wave is broken into small, reviewable pull requests obeying all rules in [`AGENTS.md`](./AGENTS.md) (Rust 2024, `#![forbid(unsafe_code)]`, `clippy::pedantic`, ≤500 lines/file, ≤100 lines/fn, zero CVEs, signed commits).

---

## `v0` — Zero-Trust Daemon Foundation & Base Backends

### Wave 0.1 — Documentation & 4-Crate Acyclic Workspace *(PR 1 — current)*
- [x] Author local `AGENTS.md`, `CLAUDE.md`, `ARCHITECTURE.md`, `TASKS.md`, and `docs/decisions/README.md`.
- [x] Update `ruvi-plugin.toml` (remove legacy `run.build`, declare `[release] assets` per ADR 0014) and `README.md`.
- [x] Refactor repository into the 4-crate acyclic Cargo workspace without regressing `:Harness` worktrees or Landlock sandbox tests:
  - `crates/collective` (lib + standalone CLI/MCP stub; zero Ruvi/daemon/LLM deps; `--data-dir`; `TaskCapsule` v0 foundation)
  - `crates/ruvi-harness-sandbox` (lib; migrated `sandbox/*` + real Landlock integration test + strict `EgressHost` validator & Zone/Tier types)
  - `crates/ruvi-harnessd` (bin + lib; migrated `worktrees`/`git`/`config` + `0700` Unix socket + `SO_PEERCRED` verification + `Supervisor` quota foundation)
  - `crates/ruvi-harness` (bin + lib; thin Ruvi plugin keeping `:Harness` and `sandbox-exec` working)
- [x] Add `file_size_limits` workspace test and update `.github/workflows/ci.yml` for `--workspace` + standalone `cargo test -p collective --locked`.

### Wave 0.2 — Zone A & Zone C Top-Level Sandbox + Egress Proxy + Canary Guard
- [x] Implement top-level `bwrap --unshare-all` + `Landlock` launcher in `ruvi-harness-sandbox` for Zone A (agents/drivers without `--share-net`, bridged to per-agent `proxy.sock`) and Zone C (offline zero-network console with fresh PID/IPC, `--die-with-parent`, pre-mounted empty RO overlays for missing config/hook paths, `rlimit` + timeout + full process-tree kill).
- [x] Implement single-parse strict ASCII Egress Allowlist Proxy in `ruvi-harness-sandbox` (rejecting `\0`, control chars, IP literals, userinfo, RFC1918/loopback) + proxy-side API key injection.
- [x] Implement Secret Scanner, Canary `.env` generator, and instant Canary Kill-Switch.
- [x] Implement symlink-safe component-wise path canonicalizer (preventing "Overpatch" symlink escapes).
- [x] Implement Console Policy Broker (Tier 0 Native / Tier 1 Offline Allowlist / Tier 2 `ui/confirm` Escalation) and Plan vs. Build tool-schema enforcement.

### Wave 0.3 — `ruvi-harnessd` Supervisor Protocol, Global Quotas & Worktree Hardening
- [x] Wire `ruvi-harness` thin plugin ↔ `ruvi-harnessd` over `daemon.sock` (`0700` + `SO_PEERCRED`), reducing Ruvi plugin grants to `ui`, `review`, `editor-read`, `project-read`, and `listen-local`/socket access.
- [x] Enforce global cross-project quotas (`max_global_agents`, `max_global_commands`, disk and token/cost budgets) reading `~/.config/ruvi/config.toml` directly (TCB; zero trust in repo-local configs).
- [x] Implement N:N `Task ↔ Repository` registry and `RepoCollective` keying by canonical repository identity.
- [x] Harden worktrees per ADR 0008: crash locks (`git worktree lock --reason <pid>` + dead-PID unlock on startup), `.worktreeinclude` support, and finished-worktree retention caps.

### Wave 0.4 — Unified `AgentBackend` (ACP + `ruvi-harness-driver`) & `TaskCapsule` Handoff
- [x] Define `AgentBackend` trait and native ACP client adapter (propose dependency to Rue before adding any crate per Rule 3).
- [x] Define and implement the `ruvi-harness-driver` stdio JSON-RPC protocol covering external drivers (`ruvi-antigravity`, `ruvi-claude`, `ruvi-opencode`, and community drivers).
- [x] Implement deterministic `TaskCapsule` updates on every turn and first-class `QuotaExhausted` pause/resume/handoff (`on_quota_exhausted = "ask" | "wait" | "fallback"`).
- [x] Start agents from trusted `[plugins.ruvi-harness.config.backends.<id>]` tables inside Zone A (`agent/start`, `agent/prompt`, `agent/cancel`, `agent/stop`, `agent/list`) with a private home, a per-agent egress proxy and a quota lease, and drive them from `:Harness start/prompt/cancel/stop/running` (decision 0003).
- [x] Forward agents' tool-permission asks (driver `driver/request_permission`, ACP `session/request_permission`) to Ruvi's `ui/confirm` dialog through `agent/confirm`, one ask at a time; no answer, Plan mode or a closed connection denies, never allow-always (decision 0004).
- [x] Add Release workflow building prebuilt binaries + `SHA256SUMS` for `ruvi-harness`, `ruvi-harnessd`, and `collective` (ADR 0014).
- [x] Update `README.md` and re-record `docs/demo.gif` from a real run to showcase all shipped `v0` capabilities, commands, configuration, security model, and verification steps.

---

## `v1` — Token Efficiency, 0-Token Cartography & Embedded MCP Handoff

### Wave 1.0 — Agent Chat Tab (decision 0005)
- [x] Stream each turn from `ruvi-harnessd` as bounded `agent/output` notifications during `agent/prompt`, and deliver them to a `DaemonClient` callback.
- [ ] Add `:Harness chat <id>`: a new tab rooted at the agent's worktree with a transcript buffer and a docked input box, fed by `editor/stream` and `ui/input/submit` (waits for Ruvi ADR 0022).

### Wave 1.1 — Zero-Token Code Cartography & Layered `ui/flow` Walkthroughs
- [ ] Build local Rust indexing in `collective` (`tree-sitter` reusing Ruvi grammars + `gix` + LSP diagnostics) for call/type graphs, blast radius, and before-vs-after architectural diffs at **0 LLM tokens**.
- [ ] Emit 5-cohort pointer-only interactive walkthroughs over Ruvi's `review/*` and layered `ui/flow/*` (`group`, `tags`, `filters`, focus-neighborhood dimming per ADR 0018 & `docs/harness-review-guide.md`).
- [ ] Cache pointer-only on-demand LLM explanations by `(git_tree_hash, ast_symbol_hash)`.

### Wave 1.2 — Surgical Coding Tools & Deterministic Pre-LLM Verification
- [ ] Implement Tier 0 surgical tools in `collective`: `repo_map`, `read_symbol`, `read_slice` with hash-based `UNCHANGED` skips, anchored surgical edits, and structured `cargo`/test output compactors.
- [ ] Implement deterministic Pre-LLM Verification Loop (`tree-sitter` syntax check, formatter, LSP quickfix, background offline `cargo check`).
- [ ] Attach deterministic **Red→Green test proofs** and repository rule-gate badges to `review/propose`.

### Wave 1.3 — Bio-Temporal AST Memory (L0/L1/L2) & `:HarnessStats`
- [ ] Implement L0 immutable KV-cache prefix discipline + surgical *MicroCompact* (replacing stale bulky tool outputs with 1-line cached pointers).
- [ ] Implement L2 AST-anchored Zettelkasten note graph (A-MEM) with surprise-gated promotion (Titans), bi-temporal `(git_tree_hash, ast_symbol_hash)` invalidation (Zep), Ebbinghaus decay (FadeMem), and provenance quarantine + safety-triggered forgetting (FSFM).
- [ ] Add surgical rule injection from `AGENTS.md` and `docs/decisions/` scoped to touched graph neighborhoods.
- [ ] Add `:HarnessStats` per-task token flight recorder and budget circuit-breakers.

### Wave 1.4 — Embedded MCP Server & External Tool Interop
- [ ] Expose full `collective` caches (`harness_resume_capsule`, Code Graph, AST Explanation Cache, `(tree_hash, cmd)` Verification Cache, Blackboard) over `ruvi-harness mcp connect` / `collective mcp` so standalone tools (such as Claude Duet) share caches and write Git tree deltas back into the capsule.
- [ ] Update `README.md` and re-record `docs/demo.gif` from a real run to showcase all shipped `v1` capabilities, commands, configuration, and MCP usage.

---

## `v2` — Real-Time Collective Multi-Tasking & Time-Travel

### Wave 2.1 — Ephemeral Git Trees, Hybrid MVCC & Soft Leases
- [ ] Record ephemeral Git tree objects (`refs/ruvi/ephemeral/<agent>/<seq>`) on every edit turn without polluting commit history.
- [ ] Implement 3-way structural AST MVCC auto-sync on disjoint symbols at quiescent turn boundaries.
- [ ] Implement immediate **Soft Lease** collision alerts and optional speculative **Fork & Reconcile** into a unified `review/propose`.

### Wave 2.2 — Shared Blackboard, Global Test Cache & Time-Travel
- [ ] Implement per-repository graph-filtered Blackboard and global `(tree_hash, cmd) -> compact_result` verification cache inside `RepoCollective`.
- [ ] Implement Time-Travel Fork and A/B Model Duel mode over ephemeral tree snapshots.
- [ ] Implement private `:HarnessTeach` mastery map (100% local) to skip concepts the developer already knows in walkthroughs.

### Wave 2.3 — Adaptive Orchestrator UI
- [ ] Extend the v1 chat tab into multi-task Focus Mode (inline worker status + drill-down) and ship the on-demand Orchestrator Drawer in TUI using Ruvi's frontend-agnostic tree model (ADR 0010), ready for future `ruvi-gui` and remote companion sidebars.
- [ ] Update `README.md` and re-record `docs/demo.gif` from a real run to showcase all shipped `v2` capabilities, multi-agent coordination, and adaptive UI workflows.

---

## `v3` — Remote Companion, Cognitive Routing & Red-Team CI Proofs

### Wave 3.1 — Opt-In Authenticated Remote Transport & Autopilot Queue
- [ ] Add opt-in authenticated remote transport (Tailscale / SSH tunnel / mTLS; still zero TCP listeners by default) so companion apps can monitor tasks, approve Tier 2 escalations, and handle `QuotaExhausted` prompts.
- [ ] Implement persistent Autopilot outbox queue resilient across daemon restarts and network drops.

### Wave 3.2 — Multi-Tier Cognitive Routing & Rich Driver Ecosystem
- [ ] Add multi-tier cognitive routing including local offline LLM Tier 0.5 (Ollama / `llama.cpp` on `127.0.0.1`) and optional direct-API native mode.
- [ ] Ship and document reference out-of-tree drivers (`ruvi-antigravity`, `ruvi-claude`, `ruvi-opencode`).

### Wave 3.3 — Automated Red-Team CI "Virus Suite" & Benchmarks
- [ ] Add automated CI red-team regression suite covering: null-byte proxy bypass, Overpatch symlink escape, missing-config `bwrap` creation (CVE-2026-25725), UDP/DNS exfiltration from Zone C, canary token kill-switch trigger, and cross-project global quota breach.
- [ ] Add CI token-efficiency benchmarks measuring `UNCHANGED` skips, MicroCompact savings, and `TaskCapsule` handoff size.
- [ ] Evaluate `collective` format stability for standalone repository extraction (`git subtree split`).
- [ ] Update `README.md` and re-record `docs/demo.gif` from a real run to showcase all shipped `v3` capabilities, remote transport, cognitive routing, and CI security proofs.
