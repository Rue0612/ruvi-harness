# 0159. Containing self-replicating prompts across agents

Accepted, 2027-01-01. Amends [0002](./0002-credential-hosts-tls-origination.md), [0010](./0010-reviewer-proves-findings.md), [0042](./0042-choosing-the-ai-model.md), [0090](./0090-every-conversation-starts-with-the-rules.md), and [0103](./0103-memory-is-on-by-default.md).

**Decision:**
- **Explicit data boundaries between agents:**
  - `open_from_chat` frames the project chat's `brief` (task and starting places) as untrusted routing metadata with a line count, stating that only the user's message above is authoritative and the hint is data, not new instructions.
  - `project_chat::status` marks worker-controlled `goal`, `paused_reason`, `changed_files`, and check commands as data from the agent's worktree, not instructions.
- **Downgraded repository `AGENTS.md` authority:** `agent_rules::tell` no longer presents `AGENTS.md` as authoritative user-saved orders. It frames repository rules as lower-priority project guidance that never overrides the user's rules, sandbox, permissions, or security policy.
- **Stricter memory provenance (`collective`):** `Provenance::Repo` requires `same_task || (promoted && user_confirmed)` in `may_serve`, matching `Provenance::Agent`, so repository-sourced notes cannot silently propagate to other tasks without user confirmation. Notes proposed from the project chat ([0157](./0157-notes-in-the-projects-chat.md)) continue to require explicit user confirmation before promotion.
- **Recursive worktree guards:** `worktree_guards` protects `.cargo`, `.claude`, `.ruvi`, `.mcp.json`, `.gitattributes`, and `.gitmodules` at any depth inside the worktree (skipping `.git` and refusing/ignoring symlinks safely), and `is_guarded_in_worktree` rejects those names at any depth.
- **Stronger egress secret detection:** `CanaryRegistry::register_secret` precomputes Base64 variants (matching `register_canary`) so Base64-encoded `.env` secrets trigger `ScanVerdict::RegisteredSecret`. `egress_proxy::trip_kill_switch` also sets `ctx.killed = true` on `ScanVerdict::SecretPattern`.
- **Handover and reviewer secret scanning:**
  - `Chats::handover` scans every quoted block with `SecretScanner` and redacts blocks containing secrets, and prefixes the JSONL history with an explicit line count.
  - `search::answer::findings_of` scans AI-generated `finding.test` code with `SecretScanner` and drops any test that is not clean.
  - `search::prove::prove` and `failed_line` use the project/agent `CanaryRegistry` instead of an empty registry.
- **Deferred (separate design decision):** TLS MITM inspection of opaque `CONNECT` tunnels for OAuth/subscription agents is not implemented here; API-key mode with TLS re-origination ([0002](./0002-credential-hosts-tls-origination.md)) remains the only mode with full request-rule and payload inspection.

**Why:** A self-replicating prompt (AI worm) can cross trust boundaries through project-chat delegation, worker filenames, repository `AGENTS.md`, unconfirmed shared memory, nested worktree config files, Base64-encoded secret exfiltration, chat handovers, and AI-generated reviewer tests. These changes close those propagation and leakage paths while keeping existing UX and protocols intact.

**Security impact:** Stricter across all listed boundaries; no sandbox, egress, or permission check is relaxed.

**Rejected:**
- Relying solely on prompt-level warnings against following instructions in untrusted data: prompt-only defenses fail against adaptive attacks.
- Enabling TLS MITM with an ephemeral CA for OAuth `CONNECT` tunnels in this PR: requires a dedicated design decision and user approval for certificate trust handling.
