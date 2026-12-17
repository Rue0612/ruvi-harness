# Wave 1.1 code cartography: design and dependency proposal

**Status:** proposed, waiting for Rue's decision. Nothing here is decided;
section 8 lists the decisions. No code lands before them.

Scope: `TASKS.md` Wave 1.1, item 1 (local symbol index, call/type graph,
blast radius at 0 LLM tokens). Also covers the `symbol` anchor and
symbol content hash that [`memory-design.md`](./memory-design.md) §5 needs:
a stable identity (`qualname` + `kind`) kept apart from a content hash of the
symbol's syntax tree that ignores whitespace and comments, tagged like
`sha256:`. Walkthroughs (item 2) and the explanation cache (item 3) will
use this index; they are designed separately.

Facts checked on 2026-12-17. Crate versions come from public indexes and
must be re-checked with `cargo deny` when a crate is actually added.

## 1. Parsing

Rue's priorities: security first, then token efficiency, then performance;
rule 3 prefers pure Rust; v1 is Rust-only and built into the harness. Rue
rejected the first draft (C `tree-sitter` in a helper): "Why C? Why not
Rust?". Repository source is attacker-controlled (rule 10), so the parser
reads hostile bytes. Facts checked on 2026-12-17 on the
[crates.io API](https://crates.io/api/v1/crates/ra_ap_syntax), the `.crate`
tarballs and the upstream repositories.

| Option | Error recovery | Safety and maturity | Cost |
|---|---|---|---|
| **`ra_ap_syntax` 0.0.372**: rust-analyzer's parser + `rowan` CST. Pure Rust, MIT OR Apache-2.0 | Yes, by design | `rust-lang` org, 17 k stars, 4.5 M downloads. One `unsafe` line in the parser crates; `rowan` and `triomphe` use `unsafe` inside | ~27 new crates, MSRV 1.98, `0.0.N` versions, pre-release `rowan` |
| `syn` 3.0.10 (dtolnay). Pure Rust, MIT OR Apache-2.0 | **None**: one `Err`, no tree | 3.5 G downloads, some `unsafe` | 0 new crates (already locked for proc macros), MSRV 1.71 |
| tree-sitter 0.27.3 + `tree-sitter-rust` (first draft) | Yes | C: 24 k lines of runtime + a 206 k-line generated `parser.c` | C compiler, confined helper |
| `mesquite` 0.26.1: safe-Rust port of the tree-sitter runtime + 58 grammars. MIT, MSRV 1.89, `forbid(unsafe_code)` | Yes | **New**: repo created 2026-10-08, 3 releases, ~1.2 k downloads, 1 star, one owner account. Self-reported 0.68-0.71x C parse time on Rust, unverified | Fails rule 3 today |
| `tree-sitter-c2rust` 0.25.2; `rustc-ap-rustc_parse` 727 | Yes; n/a | c2rust: C transpiled, 26.7 k lines with ~1000 `unsafe` lines, last release 2025-02-21 (upstream is 0.27). rustc-ap: last release 2021-07-06 | Reject both |

**Recommendation: `ra_ap_syntax`, in-process, for Rust in v1. No C, and no
helper process, in the daemon.**

- **Error recovery decides it.** The index must stay useful while agents edit.
  rust-analyzer's [architecture doc](https://github.com/rust-lang/rust-analyzer/blob/master/docs/book/src/contributing/architecture.md)
  states "parsing never fails, the parser produces `(T, Vec<Error>)`"; its
  [syntax doc](https://github.com/rust-lang/rust-analyzer/blob/master/docs/book/src/contributing/syntax.md)
  says the tree is lossless and stray input becomes an `ERROR` node.
  `syn::parse_file` returns one `Err`: one unbalanced brace drops the whole
  file from the index exactly when blast radius is wanted.
- **Token efficiency.** Every `rowan` node has an exact byte `TextRange`, so
  tools can return one symbol's source or signature instead of a file.
  `Parse::errors()` is also the syntax check that `TASKS.md` plans for the
  Pre-LLM Verification Loop (Wave 1.2): 0 tokens, one parser.
- **Security.** No C compiler, no `dlopen`; `ra_ap_*`, `rowan` and `triomphe`
  declare `build = false`. By grep, `ra_ap_parser` has one `unsafe` (a `u16`
  to `SyntaxKind` transmute behind an `assert!`) and `ra_ap_syntax` none. The
  rest sits in tree storage: `rowan` (38 lines, its own `Arc` and thin DSTs),
  `triomphe` (~140), `smol_str` (~37), `hashbrown`. Our code keeps
  `#![forbid(unsafe_code)]`, but the TCB is not `unsafe`-free: safe parser
  logic over container code, against 24 k lines of C.
- **Hostile input.** The parser's step limit *panics* ("the parser seems
  stuck" at 15 M steps, [parser.rs](https://github.com/rust-lang/rust-analyzer/blob/master/crates/parser/src/parser.rs)),
  and neither `ra_ap_parser` nor `syn` has a nesting limit (grepped), so
  `((((…` can overflow the stack (an abort, not memory corruption).
  Mitigations, all named constants: a maximum blob size; a maximum bracket
  depth checked with `ra-ap-rustc_lexer` before parsing; a parse thread with a
  fixed stack; `catch_unwind` (the workspace has no `panic = "abort"`) turning
  a panic into "blob unparsed". Worst case of a parser bug: a wrong index of a
  repository the attacker already controls; notes never grant permissions
  (`memory-design.md` §4). The indexer stays a pure `fn(path, bytes) ->
  records` in `collective` (no git, no I/O), so a sandboxed helper can wrap it
  later without changing the data.

**Costs Rue should weigh:**

- *MSRV.* 0.0.372 needs Rust 1.98; rust-analyzer's MSRV rose from 1.86 (June
  2025) to 1.98 (Aug 2026), so every bump chases stable. The workspace has
  `rust-version = "1.89"`, `rust-toolchain.toml` says `stable` (here 1.99.1).
  No release needs 1.89 or 1.90, and the newest one under it (MSRV 1.88)
  predates 2025-12-01, against rule 3's "last year". v1 needs `rust-version`
  raised to 1.98.
- *No stability promise.* `ra_ap_*` are auto-published as `0.0.N` with
  `--exact` pins ([autopublish.yaml](https://github.com/rust-lang/rust-analyzer/blob/master/.github/workflows/autopublish.yaml)),
  56 releases in 12 months; `rowan` is "deliberately kept under 1.0 and always
  makes semver-incompatible upgrades" (architecture doc) and 0.0.372 uses its
  pre-release `0.18.0-alpha.2`. Mitigation: exact-pin the four `ra_ap_*`
  crates, bump on purpose, keep one thin wrapper module (parse, walk, ranges).
- *More crates and no performance data.* About 27 new lockfile entries (§7),
  six older than rule 3's one year. I found no published throughput, build
  time or binary size for the parser crates; the §6 benchmark measures them.

**Why not `syn` (the fallback).** It adds no crates (`syn`, `proc-macro2` and
`unicode-ident` are already locked as proc-macro build dependencies) and has
MSRV 1.71. But it has no recovery, its README says it represents "most stable
Rust source and some unstable syntax", and its lexer turns `///` into
`#[doc = "…"]` attributes ([`doc_comment`](https://github.com/dtolnay/proc-macro2/blob/master/src/parse.rs)),
so a doc edit looks like an attribute edit and `ast1` (§4) could not ignore
docs without ignoring real `#[doc]` attributes. It has no node kinds (the hash
would be token-level) and needs `span-locations` for line and column.

**Later languages.** No pure-Rust parser covers many languages and meets
rule 3 today; the only multi-language one found is `mesquite`. Single-language
ones exist: `oxc_parser` (JS/TS, 0.163.0, MSRV 1.98) and `ruff_python_parser`
(Python, 0.0.24, "an internal component crate of Ruff"). Each language is its
own proposal. Where nothing pure-Rust qualifies, tree-sitter stays the plan,
**confined, never in the daemon**: static grammar crates in a helper under
`ruvi-harness-sandbox` (`bwrap --unshare-all`, Landlock, seccomp, no network,
no filesystem, `rlimit`s), length-prefixed records over pipes that the daemon
validates, a `parser` cargo feature off by default, and a CI check that the
daemon has no `ts_parser_new` symbol. Re-check `mesquite` first.

**What would change it:** `syn` instead, if Rue refuses the MSRV bump, the
crate count or the pre-release `rowan` (cost: a file with a syntax error is
unparsed). A confined helper for Rust too, if fuzzing with hostile corpora
finds a crash the caps cannot bound. `mesquite` for later languages, once it
has a year of releases, a known maintainer or wide use, and fuzzing.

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

**Recommendation: b.** No new crate, and it removes the config surface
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
- **Confinement:** `ruvi-harness-sandbox` can run the reader (git dir
  read-only, no network, no home; measured to work), now or later.
- `collective` stays git-free: its indexer is a pure function of
  `(path, blob id, bytes)` (rule 4); the standalone CLI is a Wave 1.4
  question. `memory-design.md` §5's "works today with `gix`" becomes
  `git ls-tree`; the blob id is the same.
- Not part of this design: `git status` in `worktrees/changes.rs:31` ran a
  `filter.<n>.clean` helper under the current flags (needs a hostile config;
  `--attr-source=<empty tree>` stopped it). Worth a separate fix.

**What would change it:** c or d, only in a confined helper, after 12 months
without a config, trust or pack advisory in the chosen `gix-*` set, with MSRV
fitting ours, CI watching GitHub advisories too, and a measured §6 miss caused
by process I/O. A git advisory reachable by the four read commands makes
confinement mandatory. A layout the shim cannot serve (SHA-256, nested
alternates) falls back to a.

## 3. LSP signals

TASKS.md lists "LSP diagnostics" for 1.1. **Recommendation: later (Wave
1.2).** A language server for Rust (`rust-analyzer`) runs build scripts and
proc macros, which is repository code. It belongs in Zone C next to the
Pre-LLM Verification Loop (`cargo check`, quickfix) that Wave 1.2 already
plans, not in the cartography index. The 1.1 graph is syntactic and says so
(§4).

**What would change it:** benchmarks showing syntactic edges too wrong for
blast radius to be useful (for example, most real call edges unresolved).

## 4. Symbols, graph and content hash

### Identity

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
  refused (fail closed), never disambiguated by position. So is a symbol whose
  node contains an `ERROR` node: a half-edited symbol never gets a hash.

### Content hash (exact normalization, scheme `ast1`)

Over the symbol's node, including attributes and its signature:

1. Walk the symbol's `rowan` node with `preorder_with_tokens()`.
2. Skip every token with `SyntaxKind::is_trivia()`: `WHITESPACE` and
   `COMMENT`. `///` doc comments are `COMMENT` tokens, so they are skipped;
   `#[doc = "…"]` is an attribute node and is hashed.
3. For a node, emit `0x01, u32le(len(kind)), kind`; after its children, emit
   `0x02`. For a token, emit `0x03, u32le(len(kind)), kind, u32le(len(text)),
   text`, where `text` is the token's exact source bytes. `kind` is the
   `SyntaxKind` variant *name* from its derived `Debug`: numeric ids change
   between releases and there is no `name()` API, so a parser bump can rename
   kinds. A golden-hash test corpus in CI must fail on any such change and
   force `ast2`. `rowan` has no field names, so none are hashed.
4. Prefix the stream with the domain tag `b"ruvi-symbol-hash\0ast1\0"`, the
   parser name and a fixed edition constant (`ra_ap_syntax`, 2024: the
   edition changes lexing, e.g. `gen`). Hash with SHA-256.
5. Text form: **`sha256-ast1:<64 lowercase hex>`**.

Stability: rustfmt runs, re-indentation, comment and doc-comment edits →
same hash. Any token change (body, signature, attribute, literal content)
→ new hash, same identity. A rename or a move to another file → new
identity, so the anchor no longer resolves; relocating anchors by hash is
out of scope. A parser upgrade that renames node kinds → a new scheme
(`ast2`), since the scheme tag names normalization and algorithm together.
Tagged strings are already the format (`memory-design.md` §3), so this is
not a format change.

The open question is what happens to stored anchors when the scheme moves
to `ast2`. The proposal: the daemon re-hashes each anchor at the tree
recorded in the note's `created` event and appends a `rehashed { note,
anchor, scheme }` event. It never rewrites the immutable note file. That
event is new **source data**, so it is a decision (§8).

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

## 5. Index storage

The index is **derived data**: rebuildable, never migrated
(`memory-design.md` §3).

- **Content-addressed per-blob cache:** parse output is keyed by
  `(scheme, parser pin, blob id)`. A tree's index is assembled from its blobs,
  so a new tree re-parses only the changed blobs. Agent worktrees of one
  repository share almost all their blobs.
- **v1: in memory only**, per repository, with LRU eviction by byte size
  (named constant). Cross-file resolution is recomputed per tree from the
  cached per-blob symbols. That is cheap and keeps the cache keyed purely
  by content.
- **On disk later, by the same rule as memory-design §3:** add
  `<data-dir>/repos/<repo_id>/index/cartography/` (versioned, `0700`/`0600`,
  deleted on version mismatch) only if a cold rebuild at daemon start
  exceeds the 1 s budget on the benchmark repositories.

## 6. Performance targets

Bound by `memory-design.md` §8: 100 simulated agents, harness tool calls
answer at p99 ≤ 50 ms. Cartography must leave most of that budget to
everything else:

| Measure | Target |
|---|---|
| Query (symbol lookup, blast radius at default depth), p99 under 100 agents | ≤ 5 ms, served from memory, never waits on a parse |
| Incremental re-index of one changed blob (in-process parse + extract) | ≤ 10 ms p99 |
| Cold index of a 100 kLOC Rust repository | ≤ 1 s wall time, off the request path. Queries before it finishes answer "index building", never block |
| Daemon memory per indexed 100 kLOC | documented bound, measured |

Each target is a named constant in the benchmark, measured on the harness
and Ruvi repositories. A miss reopens the parser choice (§1) with the numbers.

## 7. New crates proposed (rule 3)

`sha2` 0.11 is **already** in `Cargo.lock` (used by `ruvi-harnessd`) and is
reused, with only a new `collective` edge. Nothing here compiles C. Versions
and dates are from the crates.io API on 2026-12-17; the transitive list is
derived from crate metadata for Linux, and `cargo tree` gives the exact tree
when the crates are added.

| Crate | Version | License | Owner | Last release | Why std/existing deps can't | Features |
|---|---|---|---|---|---|---|
| `ra_ap_syntax` + transitive `ra_ap_parser`, `ra_ap_stdx`, `ra_ap_edition` | `=0.0.372` (all four) | MIT OR Apache-2.0 | `rust-lang-owner` | 2026-12-15 | No Rust parser in std or the lockfile | none |
| `rowan` (transitive) | 0.18.0-alpha.2 (pre-release) | MIT OR Apache-2.0 | `rust-lang-owner` | 2026-10-21 | Lossless syntax tree | none (`serde1` off) |
| `ra-ap-rustc_lexer` (transitive; also the depth pre-check) | 0.180.0 | "MIT / Apache-2.0" (legacy spelling; `cargo deny` must accept it) | `rust-lang-owner` | 2026-11-01 | Rust tokenizer | none |

Other new transitive crates (MIT and/or Apache-2.0; `unicode-properties` is
`(MIT OR Apache-2.0) AND Unicode-3.0`, all allowed): `rustc-literal-escaper`,
`rustc-hash` 2.1.5, `smol_str`, `triomphe`, `winnow` 0.7, `itertools` 0.15,
`either`, `smallvec`, `tracing`, `tracing-core`, `unicode-properties`,
`thin-vec`, `crossbeam-channel`, `crossbeam-utils`, `jod-thread` (the last
four only for `ra_ap_stdx`); from `rowan`: `hashbrown` 0.14.5, `rustc-hash`
1.1.0, `memoffset`, `text-size`, `countme`; and `drop_bomb`. That is 27 new
entries; `memchr`, `unicode-ident`, `pin-project-lite`, `libc` and `autocfg`
are already locked.

- **Older than rule 3's one year** (small finished crates; owners rust-lang or
  matklad, `memoffset` by RalfJung): `rustc-hash` 1.1.0 (2020-02), `drop_bomb`
  0.1.6 (2021-09), `countme` 3.0.1 (2022-03), `text-size` 1.1.1 (2023-06),
  `memoffset` 0.9.1 (2024-03), `hashbrown` 0.14.5 (2024-04). Approving §7 is
  an explicit exception for these six.
- **Duplicates** (`multiple-versions = "warn"`): `rustc-hash` 1 and 2, a third
  `hashbrown`, `winnow` 0.7 beside the locked 1.0.
- **Advisories:** RustSec has old, fixed entries for `hashbrown`, `memoffset`,
  `smallvec` and `tracing`; the versions here are past the patched ones. I
  could not read `crossbeam-*` and `thin-vec` (GitHub rate limit). The verdict
  is `cargo deny check advisories` and `cargo deny --offline check licenses
  bans sources` (rule 2), reported in the PR.

## 8. Decisions for Rue

1. **Parser:** `ra_ap_syntax` in-process, pure Rust, no C in the daemon
   (recommended); `syn` as the fallback; or a confined C `tree-sitter` helper.
   Includes raising `rust-version` to 1.98 and rewording `TASKS.md` (lines 25,
   31) and `ARCHITECTURE.md` (lines 29, 53), which say `tree-sitter` and
   "reusing Ruvi grammars".
2. **Languages in v1:** Rust only (recommended). Later languages are separate
   proposals: a pure-Rust parser if one qualifies (re-check `mesquite`), else
   tree-sitter in a confined helper.
3. **Git access:** §2b, git CLI over a shim repo with one persistent
   `cat-file --batch` (recommended) vs `gix-odb`, `gix` or `git2`; plus a git
   version floor, the `memory-design.md` §5 "works today with `gix`" line, and
   confining the reader now or later.
4. **LSP:** move from 1.1 to Wave 1.2 (recommended).
5. **Identity:** file-local `qualname` + harness `kind` enum; ambiguous
   symbols unanchorable (recommended) vs crate-level paths.
6. **Hash:** the `ast1` normalization above, SHA-256, tag
   `sha256-ast1:` (recommended) vs plain `sha256:`, or a tokens-only scheme
   that survives `SyntaxKind` renames.
7. **Scheme upgrades:** a new `rehashed` event (source data) vs letting
   symbol anchors invalidate on a parser upgrade.
8. **Storage:** in-memory per-blob cache for v1, disk only past the 1 s
   rebuild budget (recommended).
9. **New crates:** approve §7 (the four `ra_ap_*` crates, the pre-release
   `rowan` and their transitive crates, including the six older than a year).
