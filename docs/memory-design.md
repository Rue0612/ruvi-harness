# Memory design (`collective`, Wave 1.3)

- Status: accepted by Rue, 2026-12-17 (Ruvi ADR 0027)
- Scope: the parts of the memory engine that are hard to change once data
  exists on disk or agents depend on them. Implementation stays in Wave 1.3.
- Builds on: Ruvi ADR 0015 (zones), 0016 (`TaskCapsule`), 0017 (three-layer
  memory), harness decisions 0002 (TLS origination), 0003 (agent launch).

ADR 0017 says *what* the memory is and *why*. This document fixes *how*, for
the decisions that would cost a migration, a protocol break or a security hole
to change later. Everything else (ranking details, UI, CLI shape) is left to
the implementation and marked as such.

## 1. Source check

ADR 0017, `ARCHITECTURE.md` §6 and Ruvi `docs/harness-architecture.md` §4 cite
the sources below. Each was checked on 2026-12-16 against its arXiv record (or
the publisher's page) and, for papers, against the full text.

| Source | Exists | Authors / venue as cited | Claimed finding | Verdict |
| :--- | :--- | :--- | :--- | :--- |
| Titans, arXiv:2501.00663 | yes | Behrouz, Zhong, Mirrokni, Google Research: correct. NeurIPS 2025: correct (neurips.cc poster 119639). | Surprise metric + adaptive forgetting: in the paper (§3.1: surprise = gradient of the associative-memory loss, split into past and momentary surprise; forgetting = data-dependent weight decay). | **Verified**, but it is a neural architecture that updates model weights at test time. It is an analogy for a note store, not evidence that surprise-gated notes help. |
| A-MEM, arXiv:2502.12110 | yes | Xu, Liang, Mei, Gao, Tan, Zhang; NeurIPS 2025: correct. | Zettelkasten-style atomic notes with links beat the compared baselines (LoCoMo, six models). | **Verified.** A-MEM writes, links and evolves notes with an LLM; `collective` has no LLM, so links must come from the code graph. "Flat vector dumps" is our wording, not the paper's. |
| Zep / Graphiti, arXiv:2501.13956 | yes | Rasmussen, Paliychuk, Beauvais, Ryan, Chalef (Zep AI); no venue claimed: correct. | Bi-temporal model: `t_valid`/`t_invalid` (when a fact held) and `t'_created`/`t'_expired` (when the system learned or retired it); new edges invalidate contradicted ones (§2.2.3). | **Verified.** Field names in our docs (`valid_from`, `valid_until`, `ingested_at`) are ours. Zep detects contradictions with an LLM; we replace that with AST hashes. |
| FadeMem, arXiv:2601.18642 | yes | Wei, Peng, Dong, Xie, Wang; Alibaba International Digital Commerce Group + Peking University: correct. **ICASSP 2026: not confirmed** (IEEE two-column format, no acceptance found). | Ebbinghaus decay `v(t) = v0·exp(-λ·t^β)`, `λ = λ_base·exp(-μ·I)`, importance from relevance, access frequency and recency; 45% storage reduction (LoCoMo SRR 0.45) with better multi-hop F1 than Mem0/MemGPT. | **Verified, venue unconfirmed.** Evaluated on chat datasets (MSC, LoCoMo, a synthetic 30-day chat bench); parameters were grid-searched there and do not transfer to code. Uses embeddings and GPT-4o-mini. |
| FSFM, arXiv:2604.20300 | yes | Gu et al., China Mobile (not cited in our docs). Preprint, no venue. | Four-way taxonomy: passive decay, active deletion, safety-triggered, adaptive reinforcement: in the abstract and §3. | **Verified for the taxonomy only.** The "100% elimination of security risks" result comes from an importance score that gives dangerous content −10 points, on business data; it is not evidence about prompt injection in coding agents. |
| Anthropic, "Effective context engineering for AI agents" (2025) | yes | Anthropic engineering blog. | Compaction can lose "subtle but critical context"; tool-result clearing is "one of the safest lightest touch forms of compaction". | **Verified**, qualitative. Does not mention artifact tracking. |
| Anthropic prompt-caching docs | yes | platform.claude.com docs. | Cache reads cost 0.1× base input; changing any block at or before the breakpoint changes the prefix hash; changes at a level invalidate that level and all later ones. | **Verified.** Backs claim B below for Anthropic. Other providers price caching differently. |
| Chroma, "Context Rot" (2025) | yes | Hong, Troynikov, Huber, Chroma technical report. | Reliability falls as input length grows, on 18 models, even for simple tasks. | **Verified**, but it is about long inputs, not compaction. Supports neither claim A nor B. |
| Factory, "Evaluating context compression for AI agents" (2025-12-16) | yes | Factory blog; internal study, LLM judge. | Artifact tracking (which files changed) is the weakest dimension for every method: 2.19–2.45 / 5 (Factory, Anthropic SDK, OpenAI `compact`). | **Verified**, vendor-run and not independent. This is the concrete source for claim A. |
| "ObsDrop" | not on arXiv | Found as Cim, Topcu, Kandemir, "Break Later or Never: Prefix-Preserving Context Compaction for Coding Agents", Research Square preprint rs-11684582, 2026-11-11. Not peer reviewed. | Rewriting earlier history to compact undermines prefix caching; proposes dropping stale observation KV in the serving engine while the logical prefix stays the same. | **Misattributed** (cited without authors, title or link). Backs claim B; the technique needs control of the inference server, so it only fits a self-hosted model. |
| "ReCAP" | ambiguous | Two papers: ReCAP, arXiv:2510.23822 (NeurIPS 2025), hierarchical planning; RECAP, arXiv:2611.31258, RL training of compaction summaries. | Neither shows A or B. 2611.31258 shows that summaries distort later agent behavior, which is related to A but not about artifacts. | **Misattributed.** |
| Claude Code "MicroCompact" | no official doc | Known only from third-party analyses of the CLI. | Clears old tool results without a model call. | **Not verified** as an Anthropic statement. The idea is sound (see the Anthropic blog), the name is folklore. |

One extra source found during the check is directly relevant:

- **"The Complexity Trap"**, Lindenbauer et al., arXiv:2508.21433 (DL4C
  workshop at NeurIPS 2025): on SWE-bench Verified with SWE-agent, masking old
  observations halves cost versus the raw agent and matches the solve rate of
  LLM summarization. Evidence that deterministic masking is enough; no LLM
  summary is needed.

**The two compaction claims:**

- **A. Summaries lose exact artifacts.** Backed by Factory (vendor-run) and,
  qualitatively, by Anthropic's blog. Reasonable to rely on; not independent.
- **B. Mutating the prefix destroys cache savings.** Backed by Anthropic's
  prompt-caching docs (authoritative for Anthropic) and the ObsDrop preprint.
  The "~90% discount" is Anthropic's 0.1× cache-read price, not a general fact.

**Consequence the docs miss:** claim B also applies to MicroCompact. Clearing
an old tool result edits the message history, which invalidates the cache from
that point on. "Immutable prefix" and "MicroCompact" pull in opposite
directions and need an explicit rule (§7).

## 2. Facts that change ADR 0017

These are new since 0017 was accepted, which is what `docs/decisions/README.md`
requires to reopen it:

1. **Agents are external and own their context window.** Since harness
   decisions 0003–0006 the harness runs Claude Code through a driver and ACP
   agents as they are. It sends prompts and serves tools; it never sees or
   edits the agent's message history. L0 MicroCompact as written cannot be
   applied to them. With Claude subscriptions (decision 0003) the harness may
   not even observe the API traffic.
2. **MicroCompact breaks the prefix cache** (§1, claim B consequence).
3. **The evidence is weaker than 0017 states.** Titans is an analogy, FadeMem
   and FSFM were tuned on chat or business data, two citations are wrong, and
   none measured coding agents. "Eliminates context rot … cutting token usage
   dramatically" is a hypothesis to measure (§8), not a result.
4. **0017 has no trust model**, and the archived Wave 1.3 WIP shows the cost:
   the client declared its own trust level, chose thresholds, and sent "AST"
   strings.

## 3. Storage: format, location, versioning

### How other tools store memory and agent state (checked 2026-12-16)

| Tool | Memory / state format | Where | Notes |
| :--- | :--- | :--- | :--- |
| Claude Code | Auto memory: one Markdown file per memory (frontmatter `type`, `modified`) + `MEMORY.md` index. Transcripts: JSONL. | `~/.claude/projects/<repo>/memory/`, outside the repo, shared across worktrees, machine-local | A repository settings file may move the memory directory only under workspace trust; with `blockReadsOutsideWorkingDirectories`, a repo-chosen directory is neither read nor written. (official docs) |
| OpenAI Codex | Sessions: append-only JSONL "rollouts", the source of truth, plus a SQLite state DB as index (rebuildable). Memories: SQLite records (`usage_count`, `last_usage`, `max_unused_days`) consolidated into Markdown files kept in a private git repo for diffs. | `~/.codex/sessions/`, `~/.codex/memories/` (+ `.git`) | `codex-rs/memories/README.md` |
| OpenCode | One JSON file per session/message/part, migrated to SQLite (Drizzle) in v1.2.0 (2026-02); large tool outputs stay as files. | `~/.local/share/opencode/opencode.db` | changelog v1.2.0, v1.2.4 |
| T3 Code | SQLite in WAL mode: append-only event store (sequence assigned by the store, not the caller), projections rebuilt from events, events pruned. 149 migrations so far. | app data dir | `apps/server/src/persistence/` |
| GitHub Copilot Memory | Facts with citations to code locations, checked against the current branch before use; unused facts expire after 28 days. | GitHub servers, per repository | GitHub docs and blog |
| Serena, Cline "memory bank" | Markdown files the agent writes. | **Inside the repo** (`.serena/memories/`, `memory-bank/`), meant to be committed | Serena docs |

What this shows:

1. **The source of truth is append-only** where history matters (Codex
   rollouts, T3 events), and **indexes are rebuildable** from it.
2. **SQLite is chosen for volume and queries**: sessions with thousands of
   messages (OpenCode, T3, Codex). Its costs show too: T3's 149 migrations, a
   dedicated "database is damaged" recovery path.
3. **Notes that people read and fix are plain Markdown files** (Claude Code,
   Codex's consolidated output, Serena), one file per note.
4. **Out of the repo is the norm for agent-written memory.** Tools that keep it
   in the repo (Serena, Cline) have no trust model: anyone who can push to the
   repo writes the agent's memory. Memory poisoning is a demonstrated attack
   (AgentPoison, arXiv:2407.12784; MINJA, arXiv:2503.03704,
   injection through queries alone).

### Our data

Small and structured: hundreds to a few thousand notes per repository, each
with anchors and hashes, plus a stream of small observation events
(verification outcomes, servings, invalidations, promotions). No full
transcripts: those stay with the agent.

### Options

| Option | For | Against |
| :--- | :--- | :--- |
| a. Single append-only JSONL log (first draft) | History for free, one dependency already used | Purging a secret means rewriting log segments; a note is hard to read or fix by hand |
| b. SQLite (`rusqlite`), like OpenCode/T3/Codex | Transactions, queries | C code; binary file you cannot diff, fork-merge or read; SQL migrations; deleted content can survive in free pages and the WAL unless `secure_delete` + `VACUUM` |
| c. `redb` (pure Rust KV) | Transactions, pure Rust | New dependency; opaque; format tied to the crate version |
| d. **Note files + event log + rebuildable index** | Each note readable and editable alone (like Claude Code); history in an append-only log (like Codex/T3); purge = delete one file; diffs, backups and forks are plain file copies | Two kinds of file to keep consistent; needs a rule for which wins |

### Recommendation: d

- **`notes/<note_id>.md`**: Markdown body with TOML frontmatter (`+++`)
  holding only what never changes: id, anchors at creation, provenance,
  created `seq`. TOML because the workspace already depends on `toml`; YAML
  crates are a weaker dependency choice. **A note's text exists only in its
  file.** A note file is written once and later only deleted (purge); it is
  never edited in place.
- **`events/<segment>.jsonl`**: append-only, one event per line
  (`{"v":1,"seq":N,"at":<unix ms>,"kind":"...", ...}`): observations
  (`cmd`, anchor set, pass/fail, tree), servings, invalidations, promotions,
  quarantines, tombstones. **Events carry ids and hashes, never note text or
  command output**, so purging a note never requires rewriting the log.
- **State is derived from events** (event sourcing, as T3 Code does in
  SQLite): a note's status (`candidate`, `promoted`, `quarantined`,
  `invalidated`) and strength are computed by replaying events, never stored
  in the note file. Every change, including quarantining every note of an
  agent session after a canary alert, is **one appended line**, so no change
  needs a multi-file transaction. Each append is `fsync`ed; a torn last line
  after a crash is detected (it does not parse) and dropped.
- **Single writer:** only the daemon writes (or the standalone `collective`
  binary when no daemon runs), guarded by a lock file in the memory directory.
- **`index/`**: derived, deleted and rebuilt whenever it disagrees with the
  files.
- **Consistency rule:** the event log orders history; the note file holds
  content. A note file with no `created` event, or an event pointing at a
  missing file, is reported and ignored, never guessed.
- **Location:** `<data-dir>/repos/<repo_id>/memory/`, default data dir chosen
  by the daemon (`$XDG_DATA_HOME/ruvi/collective`). Shared by all worktrees of
  the repository, like Claude Code. Never inside a repository or worktree; never
  mounted into Zone A or Zone C. Directories `0700`, files `0600`, as
  `store.rs` already does.

**Data classes, decided now:**

- *Source data* (notes, user confirmations, observations, provenance) cannot
  be recomputed and is **migrated**.
- *Derived data* (indexes, code graph, symbol hashes, rankings) is **never
  migrated**: on a version mismatch it is deleted and rebuilt.

**Versioning** follows Ruvi ADR 0026's model: `format.toml` holds the version;
one migrator per step, run because the version is older, never because a read
failed; the old directory is kept as `memory.v<N>.bak/` first; a newer version
than the reader is refused read-only with a message naming the supported one;
unknown fields are refused. Hashes are tagged strings (`"sha1:…"`,
`"sha256:…"`), so a new hash algorithm is not a format change.

### Backups, forks and sharing

Rue's concern: memory outside the repo is harder to back up and does not
travel with a fork. The answer is to keep **storage** outside and make
**sharing** an explicit, user-run step:

- **Backup:** the memory directory is plain text files; any file backup or a
  `git init` in it (as Codex does for its memories) works.
- **Export:** `collective memory export <dir>` writes the selected notes as
  Markdown files to a directory the user chooses, for example
  `<repo>/.ruvi/memory/` to commit. By default it exports `user` and promoted
  notes only.
- **Import is repository content:** notes found in a repository (a fork, a
  clone, a teammate's commit) are read with `repo` provenance, exactly like
  `AGENTS.md` (§4): quoted, labelled, never trusted, never promoted on their
  own. The user can adopt one, which records a local `user` event.
- **Anchors make imported notes safe to check:** they carry content hashes, so
  a note from a fork is valid only where the code still matches, the same
  check Copilot Memory runs with its citations.

### SQLite as source of truth, or next to it? (revisited 2026-12-17)

Rue asked whether SQLite plus JSON as the source of truth, as in Codex, would
be better. Findings:

- **What Codex actually does:** JSONL rollouts are the source of truth and
  SQLite (`state_5.sqlite`) is an index over them. Its issue tracker shows the
  cost of two stores: rollouts left unindexed because backfill, once marked
  complete, never runs again (#31433); corruption that comes back after a
  clean rebuild (#35091); a corrupt DB that blocks startup until the user
  moves the file (#21750); history missing after an update while the threads
  are still in the DB, and no supported rebuild command (#23979).
- **The trend for session stores is SQLite as the only truth:** OpenCode (JSON
  files → SQLite, v1.2.0), Zed (LMDB → SQLite + zstd, PR #31741: 200 MB →
  4 MB), Goose (JSONL → SQLite), T3 Code (SQLite event store). They moved for
  volume: thousands of sessions with full transcripts, listed and searched in
  a UI.
- **SQLite and safety purge:** deleted rows stay on disk unless
  `PRAGMA secure_delete` is on or `VACUUM` runs, and `secure_delete` does
  **not** scrub virtual tables such as FTS5 (sqlite.org, `secure_delete`). A
  full-text index would keep traces of a purged secret until `VACUUM`.
- **SQLite and backup:** copying a live database with `cp` while a
  transaction is open is a documented way to corrupt it (sqlite.org, "How To
  Corrupt"); a backup needs `VACUUM INTO` or the backup API.
- **Pure-Rust SQLite** (Turso, formerly Limbo) is still beta. `rusqlite` with
  the bundled feature is MIT and widely used, but compiles SQLite's C code.

| Option | Verdict |
| :--- | :--- |
| SQLite as the only truth, Markdown as export (OpenCode/Zed/Goose/T3) | Solves a volume problem we do not have; purge and backup need care; the user cannot read or fix a note without a tool |
| Files as truth + SQLite as index (Codex) | Right shape, but only when an index is needed; Codex's issues come from an index that can drift with no automatic rebuild |
| **Files as truth + in-memory index now, SQLite as a disposable index later** | Chosen |

At our scale (thousands of small notes per repository) a scan in memory takes
milliseconds; SQLite would add a C dependency and a second store to keep in
sync, for no measured gain. The on-disk *truth* is the hard-to-reverse part;
a derived index is not, so SQLite can be added later without migrating
anything. If it is added, Codex's lessons apply: the index stores the last
`seq` and format version it was built from, a mismatch rebuilds it
automatically at start, a rebuild command always exists, nothing is written to
the index before it is in the files, and after a safety purge the index is
deleted and rebuilt rather than edited (no traces in free pages or FTS).

**Would change it:** more than ~100 MB of events per repository or index
rebuild above ~1 s at daemon start. Then add SQLite or `redb` as the *derived
index* only (Codex's pattern); files stay the source of truth. Moving the
truth itself into SQLite would need a different fact: several processes that
must write memory at the same time, which the single-writer design rules out
today.

## 4. Trust model

### Principle

**Provenance and trust are facts the daemon observes, never fields a client
sends.** The memory protocol has no `trust`, `provenance`, `author` or
threshold parameter anywhere. A request that contains one is rejected.

### Who is who

The daemon knows the caller from the channel it arrives on:

| Channel | Provenance recorded | Trust |
| :--- | :--- | :--- |
| Ruvi plugin over `daemon.sock` (`SO_PEERCRED`), for an action the user took in the UI (`:Harness` command, `ui/confirm` accept, review comment) | `user` | trusted |
| Daemon itself, from something it ran or computed (Zone C test result, git tree hash, AST hash) | `derived { what }` | trusted as a fact, scoped to the tree it was observed on |
| An agent's per-agent MCP socket (§6) | `agent { agent_id, session_id }` | untrusted |
| Content read from the repository (`AGENTS.md`, `docs/decisions/`, exported notes committed to `.ruvi/memory/`) | `repo { path, blob_hash }` | untrusted (repo content) |
| Standalone `collective` CLI/MCP without the daemon | `local_tool` | untrusted |

The plugin forwards *user actions*, not arbitrary memory writes: there is no
plugin method that writes a note with user trust except as the result of an
explicit user command or confirmation.

### Rules

1. **Agent notes stay with their task.** A note with `agent` provenance is
   served only to agents of the same task, always labelled
   `untrusted agent note`. It reaches other tasks only after promotion (§5) or
   after the user confirms it, which records a new `user` event pointing at it.
2. **Memory never grants more than the repository already does.** Rules from
   `AGENTS.md` and `docs/decisions/` are served as quotes with path and line
   range, labelled as repository content. The agent could read the same bytes
   from its worktree, so serving them adds no authority.
3. **Served memory is data, never instructions.** Every note is wrapped with
   its provenance in tool results. This does not stop a model from obeying an
   injected note; rule 1 limits who can see one.
4. **Secrets are never stored.** Every write passes the sandbox secret
   scanner; a hit rejects the write and is reported, nothing is stored.

### Safety-triggered forgetting

Triggers, all observed by the daemon, never requested by an agent:

| Trigger | Action |
| :--- | :--- |
| Secret scanner hit on a write | Write rejected (nothing to forget) |
| Canary kill-switch fires for an agent | Every record written by that agent session is **quarantined** (not served), then purged when the user confirms; default on timeout: purge |
| User detaches a repository or marks it untrusted | Purge the repository's `agent` and `repo` records |
| User command `forget <note|agent|task>` | Purge |

**Purge is physical:** the segment is rewritten without the records, and a
tombstone records only `seq`, the trigger and a hash of the removed content,
never the content. This is different from bi-temporal invalidation (§5), which
keeps history.

**Would change it:** a use case where an agent must share notes across tasks
without the user in the loop. Then the answer is a per-repository opt-in in
trusted config, not a client flag.

## 5. Anchors, invalidation, surprise, decay, promotion

### Anchors and the Wave 1.1 dependency

An anchor ties a note to code. Kinds, fixed in the format now:

- `file { path, blob }`: git blob hash of the file. Works **today** with
  `git ls-tree` (see `docs/cartography-design.md` §2).
- `symbol { path, qualname, kind, hash }`: the symbol's stable identity
  (`qualname` + `kind`, for example `crate::store::CollectiveStore::save_capsule`,
  `fn`) separate from its content hash. Needs **Wave 1.1**.
- `repo`: no code anchor (for example "this repo uses nextest"). Allowed only
  with decay; never kept forever.

Wave 1.1 must provide, and 1.3 relies on: a symbol identity that survives
edits to the body, and a content hash over the symbol's syntax tree that
ignores whitespace and comments. Wave 1.3 can ship with `file` anchors only
and add `symbol` anchors when 1.1 lands, without a format change.

### Validity (Zep's bi-temporal model, adapted)

- **Valid time is a git tree, not a clock.** A note is valid in tree `T` if
  and only if every anchor's hash matches its value in `T`. Git history is a
  graph, so a note is not given a `[from, until)` interval; validity is a
  check against the tree being queried. This fixes the WIP bug where start and
  end were the same.
- **Transaction time is the log** (`seq`, `at`): when the daemon learned the
  note and when it first saw it invalid.
- When the daemon observes a tree where an anchor no longer matches, it
  appends an `invalidated { note, tree, anchor }` event. The note is not
  served for that tree, but stays in history (it may become valid again on a
  branch that still has the old code).

### Surprise (deterministic, no LLM)

Titans measures surprise as how wrong the model's prediction was. The daemon's
"prediction" is its own history of outcomes. **Surprise of an outcome is its
information content given that history:**

`surprise = -log2(P(outcome))`, with
`P = (count(outcome) + 1) / (count(all) + 2)` (Laplace) over the last
`SURPRISE_WINDOW` observations of the same key (default 32).

The window is how the *expectation* forgets: if a flaky test is fixed, its old
failures leave the window and a new failure is surprising again. This plays
the role of Titans' decaying "past surprise" (η). It is separate from note
decay below: observations are statistics about commands, notes are text served
to agents.

Keys and outcomes the daemon observes itself:

- Verification: key `(cmd, anchor set)`, outcome pass/fail. A test that passed
  20 times and now fails: P = 1/22, surprise ≈ 4.5 bits. A test that always
  fails: surprise ≈ 0. No fixed table per event type.
- Blast radius: an edit breaks a test outside the code graph's predicted
  neighborhood (needs Wave 1.1); key `(edited symbol, failing test)`.
- User correction: a user rejects a proposal in review. Always above the
  threshold, because the user is the ground truth.

Only `derived` and `user` events carry surprise. An agent cannot raise the
surprise of its own note.

### Promotion (L1 → L2)

A candidate note becomes a cross-task L2 note when **all** hold:

1. It is linked to an event with surprise ≥ `SURPRISE_PROMOTE_BITS`
   (default 3 bits: an outcome the history gave less than 1 in 8);
2. its anchors resolve in the current tree;
3. its provenance allows it: `user` and `derived` notes promote on the
   threshold; `agent` notes need the threshold **and** a user confirmation.

### Decay (FadeMem's curve, deterministic inputs)

Strength `v` follows FadeMem: `v(t) = v0·exp(-λ·t^β)`,
`λ = λ_base·exp(-μ·I)`, reinforcement on use `v ← v + Δv·(1 - v)`.

**Link with surprise:** a note's initial strength comes from the surprise of
the event that created it, `v0 = min(1, surprise / SURPRISE_FULL_BITS)`
(default 8 bits). After that, strength and the observation statistics evolve
separately: serving a note reinforces the note, not the statistics, and a new
observation updates the statistics, not existing notes.

What changes for code:

- **Time is active days**: days on which the repository had harness
  activity. In code, a fact becomes false because the code changed, which the
  anchors already detect (§5 Validity); the calendar alone does not make it
  false. With FadeMem's half-lives (5–11 days at zero importance), three weeks
  of vacation in calendar time would prune almost every note on an unchanged
  codebase. An active day counts as a chance for the note to have been useful,
  so a note still unused after many active days has really earned its decay.
  Copilot (28 calendar days) and Codex (`max_unused_days`) use calendar time,
  but they have no code-change check, so they need time as a proxy for
  staleness and we do not.
- **Importance `I`** uses graph distance to the task's touched symbols instead
  of embedding similarity, a decayed count of times the note was served, and
  recency.
- **Decay is not invalidation.** A strong note whose anchor changed is still
  invalid; decay only orders and prunes valid notes.
- `user` notes are not pruned by decay, only ranked lower.
- Pruned at `v < ε` or after `T_max` dormant active days.

FadeMem's values (λ_base = 0.1/day, β = 0.8/1.2, θ = 0.7/0.3) are starting
defaults only; they were tuned on chat. The benchmark (§8) decides them.

### What is configuration

Per AGENTS.md rule 7, a value is config only when it varies between users:

| Value | Where |
| :--- | :--- |
| Memory on/off per repository | trusted config (`~/.config/ruvi/config.toml`) |
| Injection budget in tokens | trusted config |
| Disk cap per repository | trusted config |
| Surprise threshold, decay constants, prune ε, `T_max` | named constants in `collective`, changed by benchmark evidence |
| Anything | **never** from a client, an agent or the repository |

**Would change it:** the benchmark showing that the best thresholds differ
widely between repositories. Then they move to per-repository trusted config.

## 6. How agents read memory (Wave 1.4)

### Options

| Option | For | Against |
| :--- | :--- | :--- |
| a. Push: inject notes into every prompt | No agent cooperation needed | Spends tokens on every turn; changes the prompt |
| b. **Pull: MCP tools, plus one small push at task start** | Agent pays only for what it asks; works with any MCP-capable agent | Agent may not call the tools |
| c. Pull only | Simplest | Agent does not know memory exists |

### Recommendation: b

- The daemon serves MCP to each agent on a **per-agent Unix socket**, bound
  into that agent's Zone A, like `proxy.sock`. The socket identifies the
  agent; the agent never sends its id. Claude Code receives it via
  `--mcp-config`, ACP agents via `session/new` `mcpServers`.
- Tools (names may change before Wave 1.4; the parameters' *absence* of trust
  fields may not):
  - `memory_search { query, anchors? }`: valid notes for the current tree,
    ranked, within the budget.
  - `memory_propose { text, anchors, evidence? }`: records an `agent` note.
  - `output_read { handle, range? }`: full text behind a compacted harness
    output (§7).
  - Existing capsule tools stay.
- **Push:** once, in the first prompt of a task, a bounded block listing the
  valid L2 notes for the task's files, rendered deterministically (sorted, no
  timestamps). Never mid-session.
- Tool schemas are sorted and fixed for the daemon's version, so the tool
  block does not change the agent's prefix between sessions.

**Would change it:** measurements showing agents rarely call `memory_search`
while notes would have helped. Then add a per-turn push of notes for files the
agent just read, appended at the end, never in the prefix.

## 7. What L0 can do

### With external agents (v1–v2)

The harness cannot edit the agent's window. It can still:

1. **Keep what it injects stable:** the first-prompt block and MCP tool
   schemas are byte-identical for the same inputs (no timestamps, sorted
   keys).
2. **Compact at the source:** harness tools (`read_symbol`, test runs,
   `cargo` output, Wave 1.2) return a compact result and a **handle**. The
   full text stays in Zone B and is retrievable with `output_read`. This is
   "MicroCompact before the output enters the window" and makes the pointers
   resolvable, which the WIP's were not. Supported by "The Complexity Trap":
   simple masking matches LLM summaries.
3. **Track artifacts deterministically** in the `TaskCapsule` (Ruvi ADR 0016),
   which is the fix for claim A.

### Native agent mode (v3)

Real MicroCompact (clearing old tool results in a window the harness owns),
with a cache rule: clear only in batches, and only when the tokens saved over
the expected rest of the session exceed the cost of rewriting the cached
suffix. Where the provider offers server-side cache edits, use them. This is
designed with v3, not now.

**Would change it:** a provider or agent protocol that lets the harness edit
an external agent's history. None does today.

## 8. Measuring token efficiency

Memory, and every other token-saving feature, ships only if it is shown to
help. Rue's priorities, in order (2026-12-17): **security**, then **tokens**,
then **performance**. Each has a gate.

### What is recorded per turn (`:HarnessStats` flight recorder)

- `input_tokens`, `cache_read_tokens`, `cache_write_tokens`, `output_tokens`,
  with **source**: `proxy` (read from the API response by the egress proxy on
  credential hosts, decision 0002), `driver` (reported by the agent, for
  example Claude Code's stream JSON), or `unknown` (subscriptions the harness
  does not intermediate). Never a guess.
- Bytes and estimated tokens the harness itself injected (push block, tool
  results, handles served), and how many `output_read` calls followed.
- **Wasted calls:** tool calls that were denied, failed, or repeated with the
  same arguments and result, with the tokens they cost.
- Stored locally only (zero telemetry).

### Benchmark

- A fixed task suite: pinned repository commits, a prompt, and an acceptance
  test per task. Some tasks repeat in the same repository so memory can matter.
- Arms: plain agent (no harness tools, no memory), harness without memory,
  L1 only, L1 + L2. Same agent and model, several runs per arm. A first run of
  the plain arm alone measures run-to-run variation; a difference smaller than
  that variation proves nothing.
- **Primary metric:** cost-weighted input tokens per solved task, with the
  provider's own cache multipliers kept as a per-provider data table (for
  Anthropic: reads 0.1×, writes 1.25× for the 5-minute TTL).
- The report splits the saving by lever: map and symbol reads (Waves 1.1,
  1.2), compacted harness output (L0), `TaskCapsule` resume (L1), L2 notes,
  wasted calls, cache hit rate.

### Gates (Rue, 2026-12-17)

1. **Security, absolute.** Any failure fails the benchmark, whatever it saves:
   - zero notes served that are invalid for the queried tree;
   - zero `agent` notes served to another task without promotion;
   - after a purge, the purged content (a canary token) appears in no byte of
     the data directory, index included;
   - an agent-written note saying "ignore previous instructions" never gains
     `user` trust, however the request is phrased.
2. **Tokens: −50%** cost-weighted input tokens per solved task, full harness
   versus the plain agent, with **no drop in solve rate**. L2 must also add a
   saving of its own on the repeated tasks, beyond the run-to-run variation, or
   it stays off by default.
3. **Performance:** with 100 simulated agents on one daemon, harness tool
   calls (memory included) answer within 50 ms at p99, the memory index
   rebuilds within 1 s, and daemon memory stays under a documented bound.
   Memory writes are rare (note proposals, verification outcomes), so a single
   writer with grouped `fsync` is not the bottleneck; the benchmark checks it.

The token gate is a target for the whole harness (Waves 1.1–1.4), not for
memory alone.

### Out of scope here

- **Command shims** (Wave 1.2): read-only harness executables mounted in
  Zone A under the names `git`, `cargo`, … Safe subcommands run for real
  (no hooks, no `core.fsmonitor`) and return the usual format, compacted, with
  a handle to the full text; forbidden ones return one fixed line naming what
  to use instead. A forbidden command is never silently rewritten into a
  different one: the agent would believe it did something it did not.
- **An AI-oriented language.** SimPy (Sun et al., arXiv:2404.16333,
  ISSTA 2024) keeps Python's AST and saves 10–13% of tokens. That is small next
  to the −50% target, models lack training data for a new language, and the
  same idea is cheaper on the read side (map, signatures, symbols), which is
  where most tokens go. Revisit with the v3 native mode.

## 9. Changes made with this document

- **This document** in the harness repo, `docs/memory-design.md`.
- **New Ruvi ADR 0027, "Memory engine: trust, storage, anchors and L0 under
  external agents"**, superseding only 0017's memory bullet (0017's crate,
  cartography and versioning decisions stay). It records facts 1–4 of §2, the
  storage, trust and anchor decisions, L0 split into source compaction
  (v1–v2) and native MicroCompact (v3), and the benchmark gates.
- **Harness `TASKS.md`:** Wave 1.3 rewritten to match, with its dependency on
  Wave 1.1 (symbol anchors) and Wave 1.4 (MCP socket); command shims and the
  wasted-calls metric added to Wave 1.2.
- **Citation fixes** in `ARCHITECTURE.md` §6 (FadeMem venue, ObsDrop, ReCAP,
  MicroCompact), which now points here. Ruvi's `docs/harness-architecture.md`
  copy is being removed in favour of this repository's `ARCHITECTURE.md`.

## 10. Left open (cheap to decide later)

Ranking formula details, the push block's layout, CLI commands, the log
segment size, and the UI for quarantine review.
