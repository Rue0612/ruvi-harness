# Wave 1.1 code cartography: design and dependency proposal

**Status:** decided (Rue, 2026-12-17). Every item in section 8 is settled;
implementation follows this document.

Scope: `TASKS.md` Wave 1.1, item 1 (local symbol index, call/type graph,
blast radius at 0 LLM tokens). Also covers the `symbol` anchor and
symbol content hash that [`memory-design.md`](./memory-design.md) §5 needs:
a stable identity (`qualname` + `kind`) kept apart from a content hash of the
symbol's syntax tree that ignores whitespace, comments and docs, tagged like
`sha256-ast1:`. Walkthroughs (item 2) and the explanation cache (item 3) will
use this index; they are designed in
[`walkthrough-design.md`](./walkthrough-design.md).

Facts checked on 2026-12-17. Crate versions come from public indexes and
must be re-checked with `cargo deny` when a crate is actually added.

## 1. Parsing

**Decided (Rue, 2026-12-17): `syn`, in a confined helper process, never in
the daemon.** Rue's priorities: security first, then token efficiency, then
performance; rule 3 prefers pure Rust; v1 is Rust-only and built into the
harness. Repository source is attacker-controlled (rule 10), so the parser
reads hostile bytes. Facts checked on 2026-12-17 on the
[crates.io API](https://crates.io/api/v1/crates/syn) and the `.crate`
tarballs.

- **Crate:** `syn` **`=3.0.10`** (dtolnay, MIT OR Apache-2.0, released
  2026-11-09, MSRV 1.71, 97 M downloads). The 2.0 line is still maintained
  (2.0.119, 2026-07-15), but a fresh choice takes the newest major; both are
  already in `Cargo.lock` (proc-macro dependencies), so 3.0.10 adds **no new
  crates** and leaves `rust-version = "1.89"` unchanged. Exact pin (`=`): a
  bump is a deliberate event (see the golden test in §4).
- **Features:** `default-features = false`, `["full", "parsing", "printing",
  "visit-mut"]`. `full` is the item and expression grammar; `parsing` is
  `syn::parse_file`; `visit-mut` strips `doc` attributes at every depth;
  `printing` (already-locked `quote`) renders the normalized item back to
  tokens for the hash. No `derive`, `proc-macro`, `clone-impls` or
  `extra-traits`.
- **`proc-macro2` 1.0.107** (2026-07-19, MSRV 1.71) is a runtime dependency of
  `syn` and of the hash walk. Outside a proc macro it uses its pure-Rust
  fallback lexer. Line numbers need its **`span-locations`** feature
  (`Span::start()`/`end()`, and `byte_range()` when the feature is on);
  the helper enables it. `unicode-ident` and `quote` are already locked.
- **Weakness, accepted:** `syn::parse_file` has no error recovery: one `Err`,
  no tree. A file that fails to parse is **skipped and keeps its last good
  map** (fail closed): no partial or garbage symbols, and no half-edited
  symbol ever gets a hash. The parser also has no nesting limit (grepped:
  `syn`'s token buffer recurses unbounded), hence the caps below.
- **`syn` also has `unsafe`** (its token `Cursor`), another reason to confine.

**Confined helper (`ruvi-harness-indexer` crate, [decision 0009](./decisions/0009-parser-helper-crate.md); run by `ruvi-harness-sandbox`):** the daemon never links `syn`.
It runs a helper under the same sandbox as agents (bwrap, Landlock,
seccomp): no network, no writes, no filesystem beyond the binary. The daemon
reads committed git blobs and sends the bytes on stdin; the helper writes one
bounded symbol list (length-prefixed records) on stdout, which the daemon
validates before use. Named-constant caps: input size, bracket depth (a
cheap pre-check in the helper before `syn` runs), output size, wall time
(kill on expiry). A helper crash, timeout or cap hit means that file is
skipped and the daemon is unaffected. Cost: one process spawn per batch of
blobs (the helper takes many blobs per run), measured in §6. The parser-free
parts stay in `collective`: the `ast1` encoding, symbol records and their
validation, and the frame format (`collective::cartography::wire`), so the
daemon decodes and checks helper output without linking `syn`.

*Implemented (slice 3, `ruvi-harnessd::cartography`):* the daemon finds the
helper next to its own executable and runs it as a confined helper of
`ruvi-harness-sandbox` (`helper` module), as the git reader does: a top-level
`bwrap --unshare-all` (no network namespace shared, so no TCP, UDP or DNS;
its own PID, IPC and mount namespaces; only the policy's paths mounted,
read-only) around the `sandbox-exec` trampoline, which applies the same
allow list with Landlock: read and execute only the loader directories and
the helper, no writes, a clean environment, and CPU and open-file rlimits.
Without `bwrap` the reader refuses to open (`BubblewrapNotFound`). seccomp is
a separate wave item. A per-blob deadline kills a helper that stops answering; that
blob and a crashed one are skipped and the rest of the batch goes to a fresh
process. Answers are validated (`validate_records`) and kept in the
in-memory LRU cache of §6, keyed by scheme, parser pin and blob id; a
timeout is not cached, since it may not happen again.

*Large files (slice 4d, to meet the one-blob target of §6):* each token is
rendered and encoded once; a braced item's `ast1` encoding is its header's
with the members' encodings spliced in before the closing byte, which the
encoding allows because it is a plain concatenation. A file of 16 KiB or
more is cut into parts, one thread each (at most 8, never more than the
machine offers): runs of whole top-level items, and runs of members of a
large `impl`, `trait` or inline `mod`, each parsed behind a copy of that
item's header. `syn` trees cannot cross threads, so each thread lexes and
parses its own text; the parts' symbols, references and imports are joined
in order, the container's hash taken over all its members. The cuts come
from the bracket pre-check, which errs; a part that fails to parse or join
makes the helper index the whole file on one thread instead, so a wrong cut
costs time, never a different answer. Checked on 5,360 files (both
repositories and the dependency sources): every result identical, byte for
byte, to the single-threaded helper's.

**Wire format (Rue, 2026-12-17: JSON in length-prefixed frames, for now).**
Each frame is a `u32le` length and a payload. stdin: one frame per blob, raw
bytes. stdout: a JSON hello (`format`, `version`, `scheme`, `parser`; the
daemon refuses any mismatch), then one JSON answer per blob, in order:
`{"status":"ok","symbols":[…]}` or `{"status":"skipped","reason":…}`.
JSON reuses the existing `serde_json` decoder instead of a hand-written
binary one inside the TCB; a binary format is to be benchmarked against it
during the §6 optimization work.

**Rejected: `ra_ap_syntax` 0.0.372 (Rue, 2026-12-17).** It recovers from
errors (`Parse::errors()`), but needs ~27 new crates (a pre-release `rowan`
0.18.0-alpha.2 among them, six older than rule 3's one year), has an unstable
`0.0.N` API (56 releases in 12 months, `--exact` pins) and raises the MSRV
from 1.89 to 1.98. Its parser *panics* on a step limit and has no nesting
limit either, so it needed a helper too. Other options (not chosen):
`rustc-ap-rustc_parse` (last release 2021-07-06), `tree-sitter-c2rust`
(~1000 `unsafe` lines, stale), `mesquite` 0.26.1 (safe-Rust tree-sitter port,
MSRV 1.89; repo created 2026-10-08, ~1.2 k downloads, one owner: fails rule 3
today).

**Later languages.** tree-sitter stays deferred, one proposal per language,
and **only in the same confined helper**, never in the daemon (static grammar
crates, a `parser` cargo feature off by default, a CI check that the daemon
has no `ts_parser_new` symbol). Re-check `mesquite` first. Pure-Rust
single-language parsers (`oxc_parser`, `ruff_python_parser`) are judged then.

**What would change it:** fuzzing with hostile corpora that finds a crash the
caps cannot bound; real repositories where unparsed files (no recovery) make
blast radius too stale, which reopens an error-recovering parser with that
data.

## 2. Git access

Priorities: security (rule 10), then tokens, then performance (100 agents on
one daemon); rule 3 prefers few dependencies. The index needs four read-only
operations: commit → tree id, tree listing (`path → blob id`), blob bytes,
changed paths between two trees. Evidence and every source (checked
2026-12-17, tests on git 2.56.1):
[`cartography-git-access.md`](./cartography-git-access.md).

| Option | Security | Cost |
|---|---|---|
| a. git CLI on the real repo, current runner | `ls-tree`, `cat-file`, `rev-parse` ran no repo helper in a hostile-config test; `diff`, `log -p`, `status` did; replace refs and alternates were honored | 0 crates; 1.0–1.6 ms per spawn |
| **b. git CLI over a harness-owned shim repo** (only `objects/info/alternates`), one persistent `cat-file --batch` per repo | Repo config, attributes and `refs/replace` never read: same hostile repo, nothing ran, real blob returned. No git advisory of 2023–2026 touches these commands (all need clone, checkout or submodules) | 0 crates; 51–75 µs per blob; confinement adds one ~3 ms spawn |
| c. `gix-odb` + `gix-object` only | No config, trust or refs by construction; in-process hostile packs: 2026 advisories for crafted commit-graph and pack `.idx` abort the process | 54 crates, MSRV 1.95, breaking `0.x` monthly |
| d. `gix` umbrella | Config/trust is the weak spot: 25 advisories in 2026, e.g. GHSA-4c7q (≤ 0.90.0, linked-worktree admin dirs = our layout); `Options::isolated()` still reads `.git/config` | 88 crates (105 with tree diff); the GHSA-4c7q fix needs 0.91, MSRV 1.95 |
| e. `git2` | C parser in the daemon; 2026 libgit2 CVEs (delta allocation, PCRE overflow via revspec); libgit2 is GPL-2.0 + linking exception | 12 crates + C; against rule 3 |

RustSec has none of the 2026 `gix` or libgit2 advisories, so `cargo deny
check advisories` (rule 2) would pass c, d and e; they need another feed. The
old `hol.org` citation could not be verified; official advisories replace it.

**Decided (Rue, 2026-12-17): b, confined from the start.** No new crate, and it removes the config surface
instead of filtering it. Zed, Codex and OpenCode also use the CLI with
`core.fsmonitor=false` on repositories they do not trust.

- **Reader rules:** only `rev-parse`, `ls-tree -r -z`, `cat-file --batch` /
  `--batch-check` (size cap first) and `diff-tree --raw`; never `diff`,
  `log -p`, `status`, `--textconv`. Always `--no-replace-objects`; ids checked
  as hex; symlinks and submodules skipped; a git version floor
  (CVE-2026-111760 is fixed in 2.50.2 … 2.56.1).
- **Tokens:** backend-neutral. Tree diffs are `path → blob id` maps compared
  in memory (0 tokens); text diffs never enter the index.
- **Performance:** worktrees share one object store, so 100 agents share one
  batch process per repository plus a blob-id cache. A cold 500-file index is
  ~40 ms of git time; a spawn per blob would be 1.5 ms each.
- **Confinement:** `ruvi-harness-sandbox` runs the reader from the start
  (git dir read-only, no network, no home; measured to work). Each reader
  git process is a confined helper: `bwrap --unshare-all` with only the
  shim, the real objects directory and the system directories mounted
  read-only, around the Landlock trampoline with the same allow list.
- `collective` stays git-free: its indexer is a pure function of
  `(path, blob id, bytes)` (rule 4); the standalone CLI is a Wave 1.4
  question. `memory-design.md` §5's "works today with `gix`" becomes
  `git ls-tree`; the blob id is the same.
- Not part of this design: `git status` in `worktrees/changes.rs:31` ran a
  `filter.<n>.clean` helper under the current flags (needs a hostile config;
  `--attr-source=<empty tree>` stopped it). Fixed separately (PR
  `fix/git-hostile-config`).

**Implementation** (`ruvi-harnessd::git_reader`): the persistent process is
`cat-file --batch-command` (`info` answers type and size before `contents`
reads the bytes), and it also answers commit → tree (`info <id>^{tree}`), so
`rev-parse` needs no confined spawn of its own. Only full SHA-1 ids reach git.
Each request has a wall-clock deadline: a watchdog kills a blocked git (for
example on a FIFO planted in `objects/`) and the next read respawns it.
Layouts the shim cannot serve (nested alternates, SHA-256) are refused rather
than falling back to a; the fallback, if ever needed, is a separate decision.
The version floor refuses distribution builds that backport the fix under an
older version number.

**What would change it:** c or d, only in a confined helper, after 12 months
without a config, trust or pack advisory in the chosen `gix-*` set, with MSRV
fitting ours, CI watching GitHub advisories too, and a measured §6 miss caused
by process I/O. A git advisory reachable by the four read commands makes
confinement mandatory. A layout the shim cannot serve (SHA-256, nested
alternates) falls back to a.

## 3. LSP signals

**Decided (Rue, 2026-12-17): Rust is built in; diagnostics reuse Ruvi's
running LSP.** The harness starts no language server. It asks Ruvi for
diagnostics through Plugin API `editor/diagnostics` (the `editor-read`
capability). That API exposes no symbols or definitions, so the 1.1 graph is
syntactic and says so (§4); type-resolved edges stay out of scope. The
syntax check for the Wave 1.2 Pre-LLM loop is the same helper's parse result
(0 tokens). A server run by the harness (`rust-analyzer` executes build
scripts and proc macros, which are repository code) would belong in Zone C.

*Implemented:* Ruvi has no event for changed diagnostics, so the plugin
reads `editor/diagnostics` (every buffer) each time it sends `agent/prompt`
(`:Harness prompt` and each chat line) and attaches the entries as
`diagnostics`. Without the grant or an answer the prompt carries none. The
daemon keeps, per agent and per turn, only the entries of files inside that
agent's worktree (absolute, `..`-free paths under the worktree or its
canonical path), relative to it; the editor's other buffers, the user's
checkout included, never reach the agent, not even as a count, since Zone A
mounts only the worktree. Entries are validated and bounded
(`collective::diagnostics`: count, message length, cleaned lines). The agent
reads them with the read-only MCP tool `lsp_diagnostics` (optional `path`
prefix): errors first, 1-based `path:line:col`, at most 50 lines, with an
`output_read` handle to the full list when it is longer. A prompt without
diagnostics clears the snapshot, so the tool never passes an earlier turn's
diagnostics off as current; it says "not available" instead. These are the
diagnostics of buffers open in Ruvi when the prompt was sent: files the
agent changes during the turn are not re-checked (the Wave 1.2 loop's
offline `cargo check` covers that). A daemon-to-plugin ask during the turn
(fresh reads) was set aside: the MCP tool runs outside the turn's
connection, so it would need new plumbing into the turn loop.

**What would change it:** benchmarks showing syntactic edges too wrong for
blast radius to be useful, or a Plugin API with symbol queries.

## 4. Symbols, graph and content hash

### Identity

**Decided (Rue, 2026-12-17): file-local identity.**

`symbol { path, qualname, kind, hash }`:

- `kind`: a **harness-defined** enum, not a parser node name, so a parser
  update cannot change identity: `fn`, `method`, `struct`, `enum`, `union`,
  `trait`, `impl`, `const`, `static`, `type`, `mod`, `macro`.
- `qualname`: the nesting path **inside the file**, `::`-joined:
  `CollectiveStore::save_capsule`, `<CollectiveStore as Store>::save`,
  `tests::roundtrip`. `path` is already in the anchor. Crate-level paths
  (`crate::store::…`, the example in `memory-design.md` §5) need `mod`
  resolution (`#[path]`, `mod.rs`, `cfg`, macros) that a syntactic index
  gets wrong. Recommended: file-local.
- Ambiguity (two items with the same `qualname` + `kind` in one file, for
  example `cfg` variants) makes the symbol **unanchorable**: the anchor is
  refused (fail closed), never disambiguated by position. A file that does not
  parse yields no symbols (§1), so a half-edited symbol never gets a hash.

### Content hash (exact normalization, scheme `ast1`)

`ast1` is defined over `syn`'s tree, in the helper. For one symbol's item:

1. Clone the item and remove every attribute whose path is `doc`, at every
   depth (`syn::visit_mut`). `///` and `//!` are lexed as `#[doc = "…"]`, so
   the two forms are indistinguishable and both go; an explicit `#[doc = "…"]`
   is also dropped. Docs never change behavior, so this is deliberate. Plain
   comments never reach the tree (the lexer drops them).
2. Render the item with `quote::ToTokens` to a `proc_macro2::TokenStream`.
   Whitespace is not part of a token stream, so formatting cannot matter.
3. Walk the stream depth-first. `Ident`: `0x01, u32le(len), name`. `Punct`:
   `0x02, char as u32le, 0x00` (`Alone`) or `0x01` (`Joint`). `Literal`:
   `0x03, u32le(len), to_string()` (its source spelling). `Group`: `0x04,
   delimiter byte`, the inner stream, then `0x05`.
4. Prefix with the domain tag `b"ruvi-symbol-hash\0ast1\0syn-3.0.10\0"`
   (exact pinned version) and hash with SHA-256.
5. Text form: **`sha256-ast1:<64 lowercase hex>`**.

Stability: rustfmt, re-indentation, comment and doc edits → same hash. Any
other token change (body, signature, attribute, literal) → new hash, same
identity. A rename or move → new identity (relocating anchors by hash is out
of scope). Tagged strings are already the format (`memory-design.md` §3).

**Golden test:** a CI corpus of Rust sources with expected `ast1` hashes (also
covering doc/comment/format invariance and a changed token). `syn` is pinned
exactly; a bump that changes any golden hash is a deliberate hash-scheme
change: the new scheme gets a new tag (`ast2`), never a silent drift.

**Decided (Rue, 2026-12-17): scheme changes invalidate old notes.** After
`ast1` → `ast2`, anchors with the old tag stop matching; the notes re-confirm
with use. No `rehashed` event now. A migrator is written only if it ever
happens (no source-data change).

### Graph and blast radius

Nodes are symbols. Edges are `calls`, `references_type`, `implements`,
`contains`, resolved **by name**: in-file scope first, then `use`
imports, then a unique match across the crate. An edge that resolves to
several candidates is kept with all of them and marked `ambiguous`.
Unresolved names are counted, not dropped, so the coverage is visible.
Blast radius is reverse reachability from a set of changed symbols, bounded
by depth (named constant) and reported with the ambiguous/unresolved
counts. The architectural diff compares the graphs of two trees. Precise,
type-resolved edges need rust-analyzer: later, with §3.

*Implemented (slice 4a, wire version 2):* the helper reports, per symbol,
the raw paths it names (`collective::cartography::refs`): `calls` (a call
path, or a method name), `references_type` (types and trait bounds in
signatures, fields, bodies, patterns and struct literals; built-in
primitives left out) and `implements` (the trait of an `impl` block), plus
every module-level `use` import with its module scope. An `impl` or `trait`
symbol owns only its header; its members report their own. Macro arguments
count when they parse as a comma list of expressions (`assert_eq!`,
`format!`); other macro bodies are opaque. `contains` follows from the
qualnames. The daemon validates the lists (caps on count, path length and
segment size) and caches them with the symbols; resolution is slice 4b.

*Implemented (slice 4b, `collective::cartography::{names, graph, blast,
arch_diff}`):* a symbol's full name is its crate (the directory above `src`,
`tests`, `benches` or `examples`, dashes as underscores), its module (the
file's path below that directory; `lib`, `main` and `mod` files stand for
their directory) and its qualname; `#[path]`, `cfg` and macros are not
followed. A reference path drops `self`, `super` and `Self`, and `crate`
becomes the crate's name; it matches every symbol whose full name ends with
it. Order: same file, keeping the candidates that share the most qualname
scope with the source (so `Self::f` lands in its own `impl`); then a `use`
visible from the source (a named import whose alias is the first segment,
else glob imports); then the source's crate; then the whole tree. More than
`MAX_CANDIDATES` (16) counts as unresolved. `contains` edges link each
qualname to every symbol named by its parent (a type and its `impl`). Blast
radius follows `calls`, `references_type` and `implements` backwards
(`DEFAULT_BLAST_DEPTH` 3, capped at `MAX_BLAST_DEPTH` 16), not `contains`,
and counts the symbols reached only through an ambiguous edge as uncertain.
The architectural diff keys symbols by `(path, qualname, kind)` and edges by
their two keys, so it does not depend on node numbering. The daemon builds
a tree's graph from its cached per-blob answers (`TreeIndex::graph`),
recomputed per tree as §5 decided.

## 5. Index storage

The index is **derived data**: rebuildable, never migrated
(`memory-design.md` §3).

- **Content-addressed per-blob cache:** parse output is keyed by
  `(scheme, `syn` pin, blob id)`. A tree's index is assembled from its blobs,
  so a new tree re-parses only the changed blobs. Agent worktrees of one
  repository share almost all their blobs.
- **Decided (Rue, 2026-12-17): in memory only**, per repository, rebuilt on
  open, nothing on disk, with LRU eviction by byte size (named constant).
  Cross-file resolution is recomputed per tree from the cached per-blob
  symbols. That is cheap and keeps the cache keyed purely by content. If a
  cold rebuild ever exceeds the 1 s budget (§6), reopen this with the numbers.

## 6. Performance targets

Bound by `memory-design.md` §8: 100 simulated agents, harness tool calls
answer at p99 ≤ 50 ms. Cartography must leave most of that budget to
everything else:

| Measure | Target |
|---|---|
| Query (symbol lookup, blast radius at default depth), p99 under 100 agents | ≤ 5 ms, served from memory, never waits on a parse |
| Incremental re-index of one changed blob (helper parse + extract, spawn amortized over a batch) | ≤ 10 ms p99 |
| Cold index of a 100 kLOC Rust repository | ≤ 1 s wall time, off the request path. Queries before it finishes answer "index building", never block |
| Daemon memory per indexed 100 kLOC | documented bound, measured |

Each target is a named constant in the benchmark, measured on the harness
and Ruvi repositories. A miss reopens the parser choice (§1) with the numbers.

*Measured (slice 4d, `cargo bench -p ruvi-harnessd --bench cartography`,
2026-12-18, 4-core cloud container, release build, git reader and helper
confined, one query thread):*

| Measure | ruvi-harness (192 files, 35 kLOC) | Ruvi (365 files, 124 kLOC) |
|---|---|---|
| Cold index, scaled to 100 kLOC | 658 ms | 483–499 ms (600 ms measured) |
| Graph build (per tree, §5) | 6 ms, 7.7 k edges | 25 ms, 45 k edges |
| Blast radius p99, default depth | 0.08 ms | 0.36–0.40 ms |
| One changed blob p99, spawn subtracted | 3.7 ms | 5.5–7.8 ms over four runs; 7.7–8.9 ms with the helper inside `bwrap` (below) |
| Per-blob cache memory per 100 kLOC | 4.9 MiB | 4.0 MiB |
| References resolved / ambiguous / unresolved | 29 % / 8 % / 63 % | 38 % / 15 % / 48 % |

Every target is met. Before slice 4d the one-blob p99 on Ruvi was 9.5–14.2
ms: `syn` parses ~3 µs per line and extraction took ~1.7 µs per line, so
Ruvi's 2,940-line `motions.rs` took 17 ms. Encoding each token once brought
it to 16.5 ms on one thread, and the parts to ~6 ms. The slowest single
sample in a run is 7.5–10.9 ms and lands on a different file each run
(scheduler noise on the shared container). A function is never cut, so a
file whose bulk is one long function, like Ruvi's `grammar.rs` with a
700-line one, gains least (~6.5 ms). Since the helper also runs inside
`bwrap` (PR #55), a spawn costs 5.6–7.4 ms instead of 2–3 ms and the
one-blob p99 on Ruvi is 7.7–8.9 ms over four runs, still within the
target. A batch averages ~2 ms per blob. Unresolved references are mostly names outside the
tree (`std`, dependencies, methods on their types).

## 7. New crates (rule 3)

**One new direct dependency, no new lockfile entries.** `sha2` 0.11 is
already locked (used by `ruvi-harnessd`) and is reused. Versions and dates are
from the crates.io API on 2026-12-17.

| Crate | Version | License | Owner | Last release | Why std/existing deps can't | Features |
|---|---|---|---|---|---|---|
| `syn` | `=3.0.10` | MIT OR Apache-2.0 | dtolnay | 2026-11-09 | No Rust parser in std | `full`, `parsing`, `printing`, `visit-mut`; default off |
| `proc-macro2` (already locked) | 1.0.107 | MIT OR Apache-2.0 | dtolnay | 2026-07-19 | Token types and fallback lexer | `span-locations` |

`quote` and `unicode-ident` are already locked (as is `proc-macro2`). The
only new edges are `syn` and `proc-macro2` into the helper crate, and `sha2`
into `collective`. Run `cargo deny check advisories` and `cargo deny --offline
check licenses bans sources` (rule 2) when the dependency is added and report
the result in the PR. `syn` 2.0.119 and 3.0.10 coexist in the lock today
(`multiple-versions = "warn"`); our code uses only 3.0.10.

## 8. Decisions

1. **Parser — Decided (Rue, 2026-12-17):** `syn` `=3.0.10` in a confined
   helper (§1); `ra_ap_syntax` rejected; tree-sitter deferred, same helper.
   `ARCHITECTURE.md` updated to match.
2. **Languages in v1 — Decided (Rue, 2026-12-17):** Rust only, built in; no
   LSP server of the harness. Later languages are separate proposals.
3. **Git access — Decided (Rue, 2026-12-17):** §2b, git CLI over a shim repo
   with one persistent `cat-file --batch` per repository, confined by
   `ruvi-harness-sandbox` from the start, with a git version floor; `gix-odb`,
   `gix` and `git2` rejected for now; `memory-design.md` §5 updated.
4. **LSP — Decided (Rue, 2026-12-17):** reuse Ruvi's running LSP through
   `editor/diagnostics` for diagnostics only (§3).
5. **Identity — Decided (Rue, 2026-12-17):** file-local `qualname` + harness
   `kind` enum; ambiguous symbols unanchorable; crate-level paths rejected.
6. **Hash — Decided (Rue, 2026-12-17):** `ast1` as in §4, SHA-256, tag
   `sha256-ast1:`, redefined over `syn`.
7. **Scheme upgrades — Decided (Rue, 2026-12-17):** (a) a scheme change
   invalidates old notes, which re-confirm with use; a migrator only if ever
   needed.
8. **Storage — Decided (Rue, 2026-12-17):** in-memory index, rebuilt on open,
   nothing on disk (§5).
9. **New crates — Decided (Rue, 2026-12-17):** §7 (`syn` `=3.0.10`, features
   as listed).
