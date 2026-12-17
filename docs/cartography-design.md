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

`tree-sitter` is the only realistic parser that is incremental,
error-tolerant and multi-language. `syn` parses Rust only, fails on any
syntax error, and does not keep comments or positions the way an editor
needs. `rust-analyzer`'s `ra_ap_syntax` handles Rust only and ships about
weekly as a huge set of unstable crates. Ruvi already uses `tree-sitter` 0.25,
so the question is not *which* parser but *how its grammars reach the
harness, and where it runs*.

The runtime is C (`lib.c`, built with `cc`), and each grammar is generated C.
Repository source is attacker-controlled input (rule 10, "virus model").
Feeding it to a C parser inside the Zone B daemon puts a memory-safety bug
one crafted file away from the TCB.

How Ruvi loads grammars (read-only check of `Rue0612/ruvi` `origin/main`,
`crates/ruvi-core/src/treesitter/language.rs`): each grammar is a package
under `$XDG_DATA_HOME/ruvi/grammars/<name>/` with `grammar.toml` (upstream
URL + commit), `src/` and `lib/<name>.so`. `tree-sitter-loader` 0.25
*compiles the C source with the system C compiler on first load* and
`dlopen`s the result (`libloading` 0.8).

| Option | What runs in the TCB | Languages | Cost |
|---|---|---|---|
| a. Reuse Ruvi's installed `.so` grammars in the daemon | Native code from a user-writable directory, plus a runtime C compiler run | All Ruvi grammars | Needs `unsafe` or `tree-sitter-loader` (large dependency tree); breaks the "never run code from disk by surprise" spirit of rule 10 |
| b. Statically link `tree-sitter` + fixed grammar crates into the daemon | The C parser, on hostile input | Fixed set (Rust first) | Simple and fast; C parser bugs become daemon bugs |
| c. **Statically linked, in a confined helper process** | Nothing: the daemon never links tree-sitter | Fixed set (Rust first) | One long-lived helper per daemon, a small pipe protocol |
| d. Option c, but the helper loads Ruvi's `.so` grammars read-only | Nothing | All Ruvi grammars | Needs `unsafe` (or `tree-sitter-loader`) in the helper; trusts Ruvi's build of each grammar |

**Recommendation: c.**

- The helper is the `collective` binary started in a parse mode, inside
  `bwrap --unshare-all` + Landlock + seccomp via `ruvi-harness-sandbox`: no
  network, **no filesystem** (only the binary and its libraries mounted),
  `rlimit` caps, `--die-with-parent`. Blob bytes go in over stdin; length-
  prefixed JSON records come out over stdout. The daemon caps record count
  and size and validates every record. A helper that dies or misbehaves is
  restarted, and the blob is marked unparsed, never guessed.
- Worst case if the parser is compromised: it can lie about the index of a
  repository the attacker already controls. That can make blast radius wrong,
  or make a `symbol` anchor match when it should not, so a stale note gets
  served. Notes never grant permissions (`memory-design.md` §4), so the harm
  is bounded. Option b's worst case is code execution in the TCB.
- How the daemon avoids linking the parser: `collective` gets a `parser`
  cargo feature that is off by default. The helper binary declares it in
  `required-features`, and `ruvi-harnessd` depends on `collective` without
  it. A CI check asserts the `ruvi-harnessd` binary has no `ts_parser_new`
  symbol, so a feature-unification mistake fails CI instead of silently
  putting C in the TCB.
- Grammars: `tree-sitter-rust` only for v1, since the harness and Ruvi are
  Rust. Each new language is a new dependency proposal. Keep the grammar's
  upstream commit in line with Ruvi's pinned `rev` so the editor and the
  harness see the same trees.
- This **departs from TASKS.md** ("reusing Ruvi grammars"): we reuse Ruvi's
  grammar *choice and pins*, not its compiled `.so` files. TASKS.md wording
  changes if Rue agrees.

**What would change it:** measured helper overhead above the §6 budget →
b, accepting the risk. Demand for many languages in v1 → d. A pure-Rust
tree-sitter runtime that is maintained, fuzzed and widely used → link it
in-process.

## 2. Git access

The index is computed per git tree. It needs the tree listing (`path →
blob id`) and blob bytes.

| Option | Notes |
|---|---|
| a. **`git` CLI through the existing hardened runner** (`crates/ruvi-harnessd/src/git.rs`) | Already hooks-off, `core.fsmonitor=false`, no global config, explicit `--git-dir`/`--work-tree` for worktrees. `git ls-tree -r -z <tree>` + one long-lived `git cat-file --batch` per repo |
| b. `gix` (gitoxide) | Pure Rust, MIT/Apache-2.0, no process spawn. But it is a large crate family (dozens of `gix-*` crates even with `default-features = false`). It re-implements config and trust logic that we would have to audit against rule 10, and it has a steady flow of 2026 advisories in exactly that area, such as [GHSA-p3hw-mv63-rf9w](https://github.com/advisories/GHSA-p3hw-mv63-rf9w) (submodule path traversal, fixed in 0.83) and a [reported Nov 2026 issue where a supplied repository's config stays trusted](https://hol.org/blog/gix-150678-trust-bypass) (≤ 0.90). |

**Recommendation: a.** It adds no dependency and reuses hardening that is
already tested. `git cat-file --batch` streams blobs, so spawn cost is paid
once per repository. The daemon reads git and hands blobs to the helper.
`collective` stays git-free: its indexer is a pure function of
`(path, blob id, bytes)`, which keeps it standalone (rule 4). The standalone
`collective` CLI's own git access is a Wave 1.4 question.

`memory-design.md` §5 says `file` anchors work "today with `gix`". With this
recommendation they use `git ls-tree` instead; the blob id is the same.

**What would change it:** profiling showing process I/O over the §6 budget,
or a `gix` line with no advisories for a year and an audit of its
config/trust handling.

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

- `kind`: a **harness-defined** enum, not a grammar node name, so a grammar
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
  refused (fail closed), never disambiguated by position.

### Content hash (exact normalization, scheme `ast1`)

Over the symbol's node, including attributes and its signature:

1. Walk the subtree in pre-order with a `TreeCursor`.
2. Skip every node where `is_extra()` is true. In `tree-sitter-rust` these
   are `line_comment` and `block_comment`, doc comments included.
   Whitespace is never a node, so it is ignored without a rule.
3. For a non-leaf node, emit `0x01, u32le(len(kind)), kind`; after its
   children, emit `0x02`. For a leaf, emit `0x03, u32le(len(kind)), kind,
   u32le(len(text)), text`, where `text` is the token's exact source bytes.
   `kind` is the grammar's node-kind *name* (stable across grammar builds,
   unlike numeric ids). Field names are not hashed.
4. Prefix the stream with the domain tag `b"ruvi-symbol-hash\0ast1\0"` and the
   grammar name. Hash with SHA-256.
5. Text form: **`sha256-ast1:<64 lowercase hex>`**.

Stability: rustfmt runs, re-indentation, comment and doc-comment edits →
same hash. Any token change (body, signature, attribute, literal content)
→ new hash, same identity. A rename or a move to another file → new
identity, so the anchor no longer resolves; relocating anchors by hash is
out of scope. A grammar upgrade that renames node kinds → a new scheme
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
  `(scheme, grammar, blob id)`. A tree's index is assembled from its blobs,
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
| Incremental re-index of one changed blob (helper round trip) | ≤ 10 ms p99 |
| Cold index of a 100 kLOC Rust repository | ≤ 1 s wall time, off the request path. Queries before it finishes answer "index building", never block |
| Daemon memory per indexed 100 kLOC | documented bound, measured |

Each target is a named constant in the benchmark, measured on the harness
and Ruvi repositories. A miss reopens §1c vs §1b with the numbers.

## 7. New crates proposed (rule 3)

`sha2` 0.11 is **already** in `Cargo.lock` (used by `ruvi-harnessd`) and is
reused, with only a new `collective` edge. `cc` and `serde_json` (build
dependencies of `tree-sitter`) are already present. No `gix`,
`tree-sitter-loader` or `libloading`.

| Crate | Version | License | Maintainer | Last release | Why std/existing deps can't | Features |
|---|---|---|---|---|---|---|
| `tree-sitter` | 0.27.x ([docs.rs](https://docs.rs/crate/tree-sitter/latest), [release](https://newreleases.io/project/github/tree-sitter/tree-sitter/release/v0.27.0)); Ruvi uses 0.25 | MIT ([crates.io](https://crates.io/crates/tree-sitter)) | tree-sitter org (GitHub) | 0.27.0, late 2026 | No parser in std or the lockfile | `default-features = false` if it builds without `std` (to verify), else default `std` only; never `wasm` |
| `tree-sitter-rust` | 0.24.2 | MIT ([lib.rs](https://lib.rs/crates/tree-sitter-rust), [repo](https://github.com/tree-sitter/tree-sitter-rust)) | tree-sitter org | 2026-03-27 | The Rust grammar | none |
| `tree-sitter-language` (transitive) | 0.1 | MIT | tree-sitter org | to check | Required by both above | none |
| `streaming-iterator` (transitive) | 0.1.9 | MIT OR Apache-2.0 | sfackler | to check | Required by `tree-sitter` | none |
| `regex`, `regex-syntax` (+ `regex-automata`, and with `perf` also `aho-corasick`, `memchr`), transitive | 1.x / 0.8 | MIT OR Apache-2.0 | rust-lang (BurntSushi) | active | Required by `tree-sitter` for query predicates | as `tree-sitter` sets them; drop `perf` if `std` can be off |

All licenses are on the `deny.toml` allow list (MIT, Apache-2.0). Ruvi's
lockfile already has all of them except `tree-sitter-rust`. The exact
version, release date and maintainer
list come from crates.io when the crates are added, followed by
`cargo deny check advisories` and
`cargo deny --offline check licenses bans sources` (rule 2), reported in
the PR. All are linked only into the helper (feature `parser`), never into
the daemon.

## 8. Decisions for Rue

1. **Parser placement:** §1c (static grammars, confined helper, daemon
   never links tree-sitter; recommended), or b (in-process), or d (helper
   loads Ruvi `.so` grammars). Includes rewording TASKS.md's "reusing Ruvi
   grammars".
2. **Languages in v1:** Rust only (recommended); each further grammar is a
   separate proposal.
3. **Git access:** hardened `git` CLI (recommended) vs `gix`; update the
   "works today with `gix`" line in `memory-design.md` §5.
4. **LSP:** move from 1.1 to Wave 1.2 (recommended).
5. **Identity:** file-local `qualname` + harness `kind` enum; ambiguous
   symbols unanchorable (recommended) vs crate-level paths.
6. **Hash:** the `ast1` normalization above, SHA-256, tag
   `sha256-ast1:` (recommended) vs plain `sha256:`.
7. **Scheme upgrades:** a new `rehashed` event (source data) vs letting
   symbol anchors invalidate on a grammar upgrade.
8. **Storage:** in-memory per-blob cache for v1, disk only past the 1 s
   rebuild budget (recommended).
9. **New crates:** approve §7 (`tree-sitter`, `tree-sitter-rust` and their
   transitive crates).
