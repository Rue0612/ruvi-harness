# Wave 1.1 walkthroughs and explanation cache: design proposal

**Status:** decided (Rue, 2026-12-18). Every item in section 8 is settled;
implementation follows this document. The two Ruvi API changes (decisions 2
and 3) still need their own Ruvi ADRs.

Scope: `TASKS.md` Wave 1.1, item 2 (5-cohort, pointer-only walkthroughs over
Ruvi's `review/*` and layered `ui/flow/*`) and item 3 (cached on-demand
explanations). Both build on the symbol index, graph, blast radius and
architectural diff of [`cartography-design.md`](./cartography-design.md).

Facts checked on 2026-12-18 against Ruvi at commit `1c6a7ae`
(`crates/ruvi/docs/plugin-api.md`, `docs/harness-review-guide.md`, ADR 0018,
`crates/ruvi/src/external_plugins/review.rs`, `crates/ruvi-core/src/diff.rs`,
`crates/ruvi-core/src/flow/types.rs`) and this repository's `main`.

## 1. What exists and what is missing

- **Ruvi side (ready):** `review/propose` takes `changes: [{ path | buffer,
  version?, edits }]`. Ruvi reads the file as it is now (the open buffer if
  there is one, else the file on disk; a missing file reads as empty),
  applies the edits in memory, and computes its own hunks from the two texts
  (`compute_hunks`: `gix-imara-diff`, histogram, `postprocess_lines`). The
  user accepts or rejects hunk by hunk; the plugin gets `review/resolved`.
  `ui/flow/open` takes nodes (`kind`, `target`, `actions`, ADR 0018 `group`
  and `tags`), edges (`label`, `tags`, `style`), `filters`, `activeFilter`
  and `mode`. Limits in `flow/types.rs`: 64 nodes, 128 edges, 512 characters
  per node body, 80 per title, 32 per edge label, 12 filters, 8 tags.
- **Harness side (missing):** no post-turn review pipeline. `write_policy`
  is parsed (decision 0001) but neither `review` nor `auto_apply` does
  anything after a turn yet. The worktree module commits agent changes to
  `ruvi/agent/<id>` (`checkpoint`), so a finished turn is a committed tree.
- **Gaps found in Ruvi's API:**
  1. A review `target` points at a hunk by **index**, and only Ruvi knows
     the indices: the harness cannot point at "the hunk that changed
     `Store::save`" without recomputing Ruvi's diff.
  2. A change cannot **delete** a file: edits that empty it leave an empty
     file.

## 2. The review pipeline (prerequisite)

Walkthroughs point into a review, so the review has to exist first.

1. **Trees.** `base` is the commit the agent's worktree started from,
   recorded by the worktree module when it creates the worktree (no
   `merge-base` call). `head` is the checkpoint commit after the turn.
2. **Changed files** come from the two trees' `path → blob id` maps (already
   how cartography compares trees, 0 tokens).
3. **Which files are proposed.** A file is proposed only when the user's
   current text is still the `base` text: the plugin hashes the open buffer
   (with its `version`) or the file on disk as a git blob and compares the id
   with the `base` blob. A file the user changed since the agent started is
   **not** merged silently: it is listed in the walkthrough's summary as
   "changed on both sides" with the agent branch name, for `git merge`.
4. **Edits.** One edit per file that replaces the whole text with the `head`
   text. Ruvi re-diffs the two texts anyway, so finer edits change nothing
   in what the user sees, and the harness needs no diff code (no new crate).
5. **Not proposable:** deleted files (gap 2), binary files, files over the
   blob size cap, symlinks and submodules (cartography skips them). They are
   listed in the summary node with the reason, for `git merge`.
6. **Who sends what.** The daemon builds the payload and the flow; the thin
   plugin checks step 3 with `editor-read` and `project-read`, calls
   `review/propose`, fills the returned review id into the flow's targets,
   and calls `ui/flow/open`. The plugin's grants do not change (decision
   0001 already lists `review` and `ui`).
7. **When.** After a turn ends under `write_policy = "review"` with a new
   checkpoint, and again on a `:Harness` subcommand that reopens the last
   review of an agent. `review/resolved` with `<CR>` writes the accepted
   hunks through Ruvi; the agent branch stays as the record.

**As built** (ruvi-harness #69 and the plugin's `review` module):

- `base` is the head of the agent's previous review, kept by the plugin per
  agent and passed as `since`; the first review starts at
  `merge-base HEAD ruvi/agent/<id>`. Nothing new is recorded at worktree
  creation.
- Step 3 compares the SHA-256 of the user's text (`review::text_sha256`)
  with the daemon's `baseSha256`, not git blob ids, so the plugin needs no
  SHA-1 code. A file with CRLF line ends in git reads as changed on both
  sides, since Ruvi's buffers use `\n`.
- Deletions are listed for `git merge` until Ruvi implements ADR 0029.
- One review carries at most 6 MiB of text (daemon) and 7 MiB of JSON
  (plugin), under Ruvi's 8 MiB message cap; the rest is listed as "the
  review is full".
- A file whose hunks were partly rejected no longer matches the next
  review's base, so later changes to it are listed for `git merge`.

## 3. Walkthrough structure at 0 tokens

Everything in this section is computed from the two trees' indexes; no
model is called.

### Inputs

- `ArchDiff` between the `base` and `head` graphs: added, removed and
  changed symbols (content hash differs) and added and removed edges.
- Blast radius of the changed and removed symbols over the `base` graph,
  `DEFAULT_BLAST_DEPTH` (3), with its uncertain count.
- Files that changed but hold no Rust symbols (docs, TOML, workflows).

Both trees share almost all blobs with each other and with the index the
daemon already holds, so only changed blobs are parsed (one-blob p99 under
10 ms, `cartography-design.md` §6).

### Nodes

One node per changed, added or removed symbol, plus one per changed
non-Rust file, plus one summary node (`target: none`) that opens the flow:
counts per cohort, files left out of the review and why, and the graph's
coverage (unresolved and ambiguous references), so the user knows how much
the map can miss.

A symbol whose text changed but whose `ast1` hash did not (comments,
whitespace or docs only) is not a symbol change; when a file's only changes
are of that kind, it gets one `tip` node: "comments or formatting only".

**Budget:** at most 64 nodes and 128 edges. When symbols exceed the node
budget, they collapse to one node per file; when files still exceed it, to
one node per directory. The summary node says what was collapsed. Edges
beyond 128 are dropped, cross-cohort edges last, and counted in the summary.

### Cohorts (`group`)

Rules apply in this order; the first match wins:

| # | Cohort | Rule |
| :- | :--- | :--- |
| 5 | Tests & Docs | qualname has a `tests` segment; path under `tests/`, `benches/` or `docs/`; file name ends in `_tests.rs`; `.md` files |
| 3 | API / Contracts | `trait`; trait `impl` (`<T as Trait>`); `Cargo.toml`, `*.toml`, `*.json`, `*.yaml` files |
| 4 | UI / Presentation | path has a segment in `UI_PATH_SEGMENTS` (`ui`, `tui`, `gui`, `view`, `views`, `render`, `theme`, `keymap`, `widgets`) |
| 1 | Data / Types | `struct`, `enum`, `union`, `type`, `const`, `static` |
| 2 | Core Logic | everything else (`fn`, method, `mod`, `macro_rules!`) |

**Limits, stated honestly.** The index has no visibility, so "public API"
is approximated by traits and trait impls; a `pub fn` lands in Core Logic.
UI is a path heuristic. Security boundaries cannot be detected from syntax,
so they are not a cohort of their own (they appear as risk signals below).
If the API cohort is too thin in practice, the helper can report `pub`
cheaply; that changes the helper's wire format, not the hash or the
identity, and would be a separate change.

Inside a cohort, nodes are ordered so that a symbol comes before the
symbols that depend on it (callee before caller, type before user); cycles
and ties fall back to path, then line.

### Kinds (`kind`)

Default `explain`. `risk` only from these deterministic signals, so that
every risk badge means something:

- a removed symbol that still has incoming edges from outside the change
  (callers that will break or now resolve elsewhere);
- a changed symbol with at least `HIGH_FAN_IN` (named constant, proposed 10)
  incoming edges in `base`;
- a removed test;
- a changed file in `RISK_PATHS`: `Cargo.toml`, `Cargo.lock`, `deny.toml`,
  `build.rs`, `.github/workflows/` (dependencies, build scripts, CI).

`tip` for cosmetic-only files (above). `question` is never emitted at 0
tokens; only a model answer can raise one.

### Edges

From the graph edges between shown nodes, pointing from prerequisite to
dependent as the review guide asks: `calls` → "used by", `references_type`
→ "used by", `implements` → "implemented by", a test calling a symbol →
"verified by". Edges into a `risk` node get `style: "risk"`.

### Filters and mode

`filters`: All, Added, Changed, Removed, Risks, Blast radius (symbols outside
the change that depend on it, shown only with this filter on). Each node
carries the matching `tags`. `mode: "map"` when there are more than
`STEP_MODE_MAX_NODES` (named constant, proposed 8) nodes, else `step`.

### Bodies and targets

A node's body is a fixed English template of facts, no prose: change kind,
callers (changed / unchanged), blast radius count, uncertain count. Example:
"Changed. 4 callers, 2 of them in this change. 9 symbols depend on it (1
uncertain)."

Targets: a `review` target for the file. Pointing at the hunk needs gap 1
closed (section 4); until then, the node title carries the line range
(`Store::save · L40–58`) and the target is the file. Node ids derive from
the symbol key (path, qualname, kind), so `ui/flow/update` and the cache
(section 6) find the same node again.

### Actions

Every code-bound node gets `reply` (`r`, input) and `edit` (`e`, input) from
the review guide, and `explain` (`x`, no input), which asks for the cached
explanation of section 5. `edit` runs a Build-mode turn in the author's
worktree; its checkpoint goes through section 2 again as a follow-up review
linked into the same flow.

**As built** (the daemon's `walkthrough` module, called by `review/prepare`; the plugin opens the flow after `review/propose`):

- `walkthrough::build_flow` returns `ui/flow/open` parameters from the base
  and head symbol graphs, the changed files and the files left for
  `git merge`. Review targets carry `file` only; the plugin writes the
  review id into them before opening the flow, and drops the target of a
  file it did not propose (changed on both sides), saying why in the body.
- The daemon keeps one blob cache (64 MiB) for every review, so a turn
  parses only the blobs it changed.
- Nodes for symbols outside the change ("Blast radius" filter) are not
  drawn: Ruvi shows every node when no filter is active, so they would
  crowd the change. The summary gives their count instead.
- Actions (`reply`, `edit`, `explain`) come with section 5.
- A file the review left out keeps its node, with no target and the reason
  in its body.

## 4. Pointing at a hunk

| Option | Cost | Risk |
| :--- | :--- | :--- |
| **a. Ruvi accepts a line in a review target** (`{ "kind": "review", "review", "file", "line" }`, a line of the new text; Ruvi picks the hunk that contains it, it already has `hunk_at_row`) | One optional field in Ruvi's plugin API, backward compatible like ADR 0018; a Ruvi ADR | None found |
| b. Harness recomputes Ruvi's diff | `gix-imara-diff` as a new dependency here, same algorithm and post-processing | Breaks silently when Ruvi changes its diff |
| c. File-level targets only | Nothing | The reviewer finds the hunk by hand |

**Recommendation: a**, with c until Ruvi ships it. `review/focus` would take
the same `line`.

## 5. On-demand explanations

### When tokens are spent

Bodies are free facts (section 3). A model is called only when the user
asks on a node: `explain`, `reply` or `edit`. The review guide's example
fills every body with model prose up front; that costs tokens on every turn,
for nodes most users never read, so it is rejected.

### Who answers

| Option | Quality | Tokens | Availability |
| :--- | :--- | :--- | :--- |
| **a. The author agent's live session, in Plan mode** | Knows why it made the change | Small: its context is already cached by the provider | Only while that session lives and is idle |
| b. A fresh Plan-mode session of the same agent | Reads the change cold | Session start (system prompt, tools) per question, or one long-lived explainer per repository that grows | Always |
| c. A direct model API call through the proxy | Reads the change cold | Least | Only users with an API key; subscription users have none (the proxy injects API keys only, decision of 12-15) |

**Recommendation: a, falling back to b** (one fresh Plan-mode session of the
same agent, closed when the flow closes) when the author is gone or busy.
Plan mode has no write tools, so an `explain` or `reply` cannot change
files; `edit` is the only Build-mode path.

### What the model gets

Only what the review guide's minimal round-trip lists: the node (title,
kind, facts), the `before` and `after` text of the symbol's line range (not
the file, not the repository), and for `reply` the user's text and the
parent clarification nodes on the branch. The prompt asks for at most two
sentences and no code.

### Output rules

The answer is untrusted model output computed from repository text that may
carry prompt injections. Before it becomes a node or a cache entry:

- trimmed to `MAX_NODE_BODY_CHARS` (512) and one paragraph;
- rejected if it holds a code fence or control characters (pointer-only
  rule), and the user sees "no answer" with a retry action;
- passed through the memory secret scanner (`memory-design.md` §4), and
  dropped on a hit;
- recorded with provenance `agent { agent_id, session_id }`, never `user` or
  `derived`.

Ruvi draws node bodies as plain text, so an answer cannot add actions,
targets or links.

**As built** (`review/explain`, daemon side): Rue chose (2026-12-19) to
have the question **wait for the author's current turn** instead of starting
a second session, with a way to cancel it while it waits
(`review/explain_cancel`). The question runs in the author's own session in
Plan mode with `confirm` off, so every tool ask is denied, and the answer is
checked against the agent's own registered secrets and canaries. The cache
key's model part is a hash of the agent's configuration, since the daemon
does not see the model id. How answers show in Ruvi (beside the node, as a
branch, and in a code view with margin comments) waits for a Ruvi ADR.

## 6. Explanation cache

### Key

`TASKS.md` says `(git_tree_hash, ast_symbol_hash)`. The tree hash changes
with any edit anywhere in the repository, so the cache would almost never
hit after the next turn; the symbol hash alone ignores that an explanation
of a change depends on both sides and on what the symbol uses.

**Proposed key:** SHA-256 over
`(cache scheme, prompt template version, agent id, model id, symbol key,
before ast1 hash, after ast1 hash, sorted ast1 hashes of its depth-1
neighbors in head)`.

- before and after hashes: the explanation is about the change, not the
  symbol;
- depth-1 neighbors: a caller or callee whose code changed can make the old
  explanation wrong; depth 1 keeps hits likely while catching the common
  case;
- prompt version and model: a new prompt or model never serves old answers.

Only `explain` is cached. `reply` answers a free question and `edit` makes a
patch; neither repeats often enough to cache.

### Storage

| Option | For | Against |
| :--- | :--- | :--- |
| **a. On disk, content-addressed**, `<data-dir>/repos/<repo_id>/explanations/<key>.toml`, immutable, count cap with least-recently-used eviction (named constant) | Answers cost tokens; survives restarts; Wave 1.4 shares this cache over MCP | One more directory to purge on `forget` and repository detach |
| b. In memory only | Nothing on disk, like the index (decision 8 of the cartography design) | Every restart pays again for the same answers |

**Recommendation: a.** Unlike the index, an explanation is not rebuildable
for free. Same rules as memory notes: never in a worktree or Zone A, purged
with the repository's memory, entries carry their provenance. When Wave 1.4
serves them over MCP, they go out as data with that provenance, never
inserted into an agent prompt as instructions.

**As built** (the daemon's `explain` module, not yet called): `cache_key`
follows the key above with `CACHE_SCHEME` `ruvi-explain-v1` and
`PROMPT_VERSION` 1; `sanitize` applies the output rules of §5, folding line
breaks into one paragraph and refusing code fences, control characters and
anything the sandbox `SecretScanner` flags (credential patterns, plus
secrets and canaries registered for the agent); `ExplanationStore` keeps
`MAX_CACHED_EXPLANATIONS` (2048) answers per repository with their
provenance, and `purge` removes them with the repository's memory.

## 7. Configuration and constants

No new configuration key in v1. Proposed named constants:
`UI_PATH_SEGMENTS`, `RISK_PATHS`, `HIGH_FAN_IN` (10), `STEP_MODE_MAX_NODES`
(8), `MAX_CACHED_EXPLANATIONS` (to size), plus Ruvi's flow limits mirrored
as constants and checked before sending. Turning walkthroughs off, or
asking for explanations up front, would be a key under
`[plugin.ruvi-harness.config]`, so an ADR and Rue's approval, only if
someone asks.

**Performance target (proposed):** the walkthrough is ready within 100 ms
of the checkpoint for a turn that changes up to 20 files, cold index for the
changed blobs only.

## 8. Decisions

1. **Review pipeline — Decided (Rue, 2026-12-18):** section 2 (whole-file edits; only files
   the user has not changed since the agent started; the rest, deletions and
   binaries listed for `git merge`). Rejected: a 3-way merge into the user's
   text (needs a merge algorithm, can mis-merge silently); fine-grained edits
   from a diff crate (new dependency, no visible gain).
2. **Hunk pointers — Decided (Rue, 2026-12-18):** section 4 option a, a Ruvi ADR adding
   `line` to review targets and `review/focus`; file targets until then.
3. **File deletions — Decided (Rue, 2026-12-18):** a separate Ruvi ADR for a delete change in
   `review/propose`; until then deletions are listed, not proposed.
4. **Structure — Decided (Rue, 2026-12-18):** section 3 (cohort rules, risk signals, node
   budget, filters), at 0 tokens.
5. **When tokens are spent — Decided (Rue, 2026-12-18):** only on `explain`, `reply` and
   `edit`; no model prose up front.
6. **Who explains — Decided (Rue, 2026-12-18):** the author agent in Plan mode, falling back
   to a fresh Plan-mode session of the same agent.
7. **Cache key — Decided (Rue, 2026-12-18):** section 6 key instead of
   `(git_tree_hash, ast_symbol_hash)`; `TASKS.md` updated once decided.
8. **Cache storage — Decided (Rue, 2026-12-18):** on disk, content-addressed, under the
   repository's data directory, purged with its memory.
9. **Configuration — Decided (Rue, 2026-12-18):** none in v1; constants as in section 7.
