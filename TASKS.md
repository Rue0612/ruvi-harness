# `ruvi-harness` Roadmap (`v0` → `v3`)

Canonical architecture lives in [`ARCHITECTURE.md`](./ARCHITECTURE.md) and the cross-repo ADRs in [`Rue0612/ruvi/docs/decisions/`](https://github.com/Rue0612/ruvi/tree/main/docs/decisions).

Each wave ships as small, reviewable PRs following [`AGENTS.md`](./AGENTS.md).

---

## `v0` — Zero-Trust Daemon Foundation & Base Backends *(shipped; details in README and git history)*

- [x] 0.1 Docs and the 4-crate acyclic workspace (5 crates since decision 0009), with the `file_size_limits` test and standalone `collective` CI.
- [x] 0.2 Zone A/C top-level `bwrap` + Landlock, strict egress proxy, secret scanner and canary kill-switch, symlink-safe paths, Tier 0/1/2 console broker, Plan vs. Build.
- [x] 0.3 Plugin ↔ `ruvi-harnessd` over `daemon.sock`, global quotas from trusted config, N:N `Task ↔ Repository`, hardened worktrees (ADR 0008).
- [x] 0.4 `AgentBackend` (ACP + `ruvi-harness-driver`), `TaskCapsule` + `QuotaExhausted`, agents in Zone A (decision 0003), tool-permission asks (decision 0004), release workflow (ADR 0014), README + demo GIF.

---

## `v1` — Token Efficiency, 0-Token Cartography & Embedded MCP Handoff

### Wave 1.0 — Agent Chat Tab (decision 0005)
- [x] Stream each turn from `ruvi-harnessd` as bounded `agent/output` notifications during `agent/prompt`, and deliver them to a `DaemonClient` callback.
- [x] Add `:Harness chat <id>`: a new tab rooted at the agent's worktree with a transcript buffer and a docked input box, fed by `editor/stream` and `ui/input/submit` (waits for Ruvi ADR 0022).

### Wave 1.1 — Zero-Token Code Cartography & Layered `ui/flow` Walkthroughs
- [x] Build local Rust indexing in `collective` (`syn` in a confined helper process, Rust only for v1, + git; see `docs/cartography-design.md`) for call/type graphs, blast radius, and before-vs-after architectural diffs at **0 LLM tokens**, meeting the design's §6 targets.
- [x] Reuse diagnostics from Ruvi's LSP via `editor/diagnostics` (`docs/cartography-design.md` §3).
- [ ] Emit 5-cohort pointer-only interactive walkthroughs over Ruvi's `review/*` and layered `ui/flow/*` (`group`, `tags`, `filters`, focus-neighborhood dimming per ADR 0018 & `docs/harness-review-guide.md`).
- [ ] Cache pointer-only on-demand LLM explanations by change and neighborhood (`docs/walkthrough-design.md` §6).

### Wave 1.2 — Surgical Coding Tools & Deterministic Pre-LLM Verification
- [ ] Implement Tier 0 surgical tools in `collective`: `repo_map`, `read_symbol`, `read_slice` with hash-based `UNCHANGED` skips, anchored surgical edits, and structured `cargo`/test output compactors.
- [x] Implement deterministic Pre-LLM Verification Loop: agent tool `verify` (`syn` syntax check in the confined helper, `cargo fmt --check`, offline `cargo check`), files hashed and read in Zone C, cached by worktree fingerprint; runs only when the agent calls it ([`docs/verification-design.md`](./docs/verification-design.md)).
- [x] Report the line and column of a syntax error from the parser helper (wire format bump, `docs/verification-design.md` §6).
- [ ] Add the LSP quickfix step once Ruvi's Plugin API can list and apply code actions (`docs/verification-design.md` §6).
- [ ] Attach deterministic **Red→Green test proofs** and repository rule-gate badges to `review/propose` (proposal in [`docs/test-proofs-design.md`](./docs/test-proofs-design.md)).
- [x] Mount read-only command shims (`git`, `cargo`, …) in Zone A: safe subcommands run for real (no hooks, no `core.fsmonitor`) and return compacted output with a handle to the full text; forbidden ones return one fixed line naming the alternative, never a silent rewrite ([`docs/memory-design.md`](./docs/memory-design.md) §8; proposal in [`docs/command-shims-design.md`](./docs/command-shims-design.md)).
- [x] Record wasted tool calls (denied, failed, repeated) and their token cost in the flight recorder.

### Wave 1.3 — Memory (L0/L1/L2) & `:HarnessStats` ([`docs/memory-design.md`](./docs/memory-design.md), Ruvi ADR 0027)
Depends on Wave 1.1 for `symbol` anchors (ships with `file` anchors before that) and on Wave 1.4 for the per-agent MCP socket.
- [ ] Store memory as immutable note files (Markdown + TOML frontmatter) plus an append-only JSONL event log under `<data-dir>/repos/<repo_id>/memory/`, never in a worktree or Zone A; state derived from events; single writer; versioned `format.toml` with one migrator per step; derived index rebuilt, never migrated.
- [ ] Assign provenance and trust in the daemon from the channel (`user`, `derived`, `agent`, `repo`, `local_tool`); no trust or threshold field in any request; agent notes stay in their task until promoted and confirmed.
- [ ] Safety-triggered forgetting: reject writes that hit the secret scanner; quarantine then physically purge an agent session's notes on a canary alert; purge on repository detach or `forget`.
- [ ] Validate notes per queried git tree from anchor hashes (`file { path, blob }`, `symbol { path, qualname, kind, hash }`); record invalidation events, never `[from, until)` intervals.
- [ ] Compute surprise as `-log2 P(outcome)` (Laplace, last 32 observations per key) from daemon-observed outcomes; promote at ≥ 3 bits; FadeMem decay over active days with graph-distance relevance.
- [ ] L0 under external agents: byte-stable injected content (first-prompt block, sorted MCP tool schemas) and source-side compaction of harness output with resolvable `output_read` handles. Native MicroCompact waits for v3.
- [ ] Export notes to a user-chosen directory; read committed notes with `repo` provenance.
- [ ] Add `:HarnessStats` per-turn token flight recorder (with token source `proxy`/`driver`/`unknown`) and budget circuit-breakers.
- [ ] Run the benchmark gates: security invariants absolute; −50% cost-weighted input tokens per solved task with no drop in solve rate; p99 ≤ 50 ms with 100 simulated agents.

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
