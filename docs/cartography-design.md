# Code cartography design

Decided, 2026-12-17, and built. A local index of symbols, their links and their blast radius, at 0 tokens. Walkthroughs use it ([design](./walkthrough-design.md)), and memory anchors too ([design](./memory-design.md) §5). Code cites the section numbers.

## 1. Parsing

**`syn` `=3.0.12`, in a sandboxed helper, never in the daemon.** Repository source is hostile, and `syn` has no nesting limit and uses `unsafe`.

- Features: `full`, `parsing`, `printing`, `visit-mut`. `proc-macro2` adds `span-locations`, for line numbers. No new crate in `Cargo.lock`.
- `syn` doesn't recover from errors. A file that doesn't parse is skipped and keeps its last good map.
- The helper is `ruvi-harness-indexer` ([decision 0009](./decisions/0009-parser-helper-crate.md)). It runs in a sandbox of Ruvi's service: no network, no writes, no files but its own, a clean environment, and CPU and open file limits. Without one it doesn't run.
- Limits: input size, bracket depth (checked before `syn`), output size and time. A crash, timeout or limit skips that file, and the rest goes to a new process. A timeout isn't cached.
- The first file is answered alone, then up to 8 are parsed at once. A crash or timeout after the first answer doesn't show which file caused it, so a new process starts at the first file without an answer. Only a file that fails first in its process is skipped.
- **Format:** `u32le` length, then the payload. In: file bytes. Out: a JSON hello (`format`, `version`, `scheme`, `parser`; any difference is refused), then one JSON answer per file: `{"status":"ok","symbols":[…]}` or `{"status":"skipped","reason":…}`. JSON reuses `serde_json`, so the daemon has no new decoder.
- Files of 16 KiB or more are split between up to 8 threads, at whole items. If a part fails, the whole file runs on one thread, so the result never changes.

**Rejected:**
- `ra_ap_syntax`: recovers from errors, but adds about 27 crates, has no stable API and needs Rust 1.98. It also needs a helper.
- `mesquite`: new, with one owner. `rustc-ap-rustc_parse` and `tree-sitter-c2rust`: abandoned.

**Other languages** come later, one proposal each, in the same helper. tree-sitter never goes in the daemon.

**Reopen if** fuzzing finds a crash that the limits don't stop, or files that don't parse make blast radius too old.

## 2. Git access

Research: [`cartography-git-access.md`](./cartography-git-access.md).

| Option | Result |
|---|---|
| a. Git CLI on the real repository | Replace refs and alternates are obeyed |
| **b. Git CLI on our own shim repository** | **Chosen.** The repository's config, attributes and replace refs are never read. No new crate |
| c. `gix-odb` | Crafted packs can crash the daemon. 54 crates, Rust 1.95 |
| d. `gix` | Reads the repository's config, 25 advisories in 2026. 88 crates |
| e. `git2` | C parser in the daemon, new CVEs, GPL with an exception |

### 2b. The reader

- The shim holds only `objects/info/alternates`, which points to the real objects.
- Commands: `cat-file --batch-command`, `ls-tree -r -z`, `diff-tree --raw` and `rev-list`. Never `diff`, `log -p`, `status` or `--textconv`. Always `--no-replace-objects`.
- Ids must be full SHA-1. Size is checked before reading. Symlinks and submodules are skipped.
- It runs in a sandbox with the shim, objects and system directories read-only, and no network.
- One process per repository, shared by every worktree. A time limit kills it if it hangs, and the next read starts another.
- **Git version:** it must have the fix for CVE-2026-111760 (2.50.2 to 2.56.1). A distribution that fixed an older version is refused too.
- SHA-256 repositories and nested alternates are refused.

**Reopen if** a Git advisory reaches these commands, or `gix` has 12 months with no config, trust or pack advisory and Git is too slow.

## 3. LSP

The harness starts no language server. The plugin reads Ruvi's `editor/diagnostics` with each prompt and sends them as `diagnostics`.

- The daemon keeps only those of files in the agent's worktree, for that turn, checked and limited in size.
- The agent reads them with `lsp_diagnostics` (optional `path`): errors first, `path:line:col` from 1, up to 50 lines, then an `output_read` handle.
- No language server runs in a worktree, so the tool's description and every answer say an empty list proves nothing and point to the build or tests through `shell_cargo`.
- No diagnostics in a prompt means "not available", never the old ones. Files the agent changes in the turn aren't checked again; `verify` does that.

**Rejected:** our own `rust-analyzer`. It runs build scripts and macros, which are repository code.

**Reopen if** links by name prove too wrong, or Ruvi's API gets symbol queries.

## 4. Symbols and graph

### Identity

`symbol { path, qualname, kind, hash }`

- `kind` is ours, not the parser's: `fn`, `method`, `struct`, `enum`, `union`, `trait`, `impl`, `const`, `static`, `type`, `mod`, `macro`.
- `qualname` is the path inside the file: `CollectiveStore::save_capsule`, `<CollectiveStore as Store>::save`, `tests::roundtrip`. A crate path would need `mod`, `cfg` and macros, which we would get wrong.
- Two symbols with the same name and kind in a file can't be anchors. Position never decides.

### Content hash (`ast1`)

1. Remove every `doc` attribute, at any depth. Comments are already gone.
2. Turn the item into tokens with `quote::ToTokens`.
3. Walk them: `Ident` `0x01, u32le(len), name`. `Punct` `0x02, char as u32le`, then `0x00` (`Alone`) or `0x01` (`Joint`). `Literal` `0x03, u32le(len), text`. `Group` `0x04, delimiter`, its tokens, `0x05`.
4. Add the prefix `b"ruvi-symbol-hash\0ast1\0syn-3.0.10\0"` and hash with SHA-256. The tag names the release that `ast1` was made with, and stays while a newer pinned release gives the same hashes.
5. Write `sha256-ast1:<64 lowercase hex>`.

Format, comments and docs don't change the hash. Any other token does. A rename or a move is a new symbol.

A CI test holds expected hashes. If a new `syn` changes one, the scheme becomes `ast2`, and old anchors stop matching until notes are confirmed again.

### Graph and blast radius

- Links: `calls`, `references_type`, `implements`, `contains`. They are found **by name**. The types written in the code say whose method a call is ([below](#whose-method)).
- A name is searched in the file, then in `use`, the crate and the whole tree. With several matches, all stay and are marked `ambiguous`. More than 16 (`MAX_CANDIDATES`) is `unresolved`. Both are counted, so you see what the map misses.
- A method called on a value the code says nothing of is `ambiguous` when the standard library has one of that name too, even with a single match ([decision 0108](./decisions/0108-a-common-name-proves-no-link.md)).
- A path is followed through the `use` of the modules it names, so `ui::render` finds `dialog::render` behind `pub use dialog::render`. Up to 32 `use` items for each name ([decision 0109](./decisions/0109-links-through-use-and-types.md)).
- A path through a type uses the type too: `Disk::new()`, `Disk::default()` and `Disk::Full` all use `Disk`. A type and its `impl` blocks count as one target.
- A path that isn't called counts as `references_type`: a constant, a variant or a function given as a value. A single lower-case name doesn't, because it is almost always a local variable.
- A crate goes by the name in its `Cargo.toml`, or by its directory's when the manifest has no plain `name = "…"` line. The daemon only looks for that line, with limits on size and characters; it doesn't parse TOML.
- A call or a type never points at a module, so `text.parse()` doesn't "use" a module named `parse`.
- `#[path]`, `cfg` and macro bodies aren't followed, except arguments that are plain expressions (`assert_eq!`, `format!`).
- Blast radius follows every link but `contains` backwards, 3 deep by default and 16 at most. Symbols reached only through an ambiguous link are uncertain.
- The review map draws only sure links, and says the others in words ([decision 0150](./decisions/0150-only-a-sure-link-is-drawn-in-a-review.md)).
- Known gaps: a type with more than 16 `impl` blocks in its crate is lost, and a `use` inside a function isn't seen.
- The architecture diff compares two graphs by `(path, qualname, kind)`.

### Whose method

`disk.save()` is the `save` of `disk`'s type ([decision 0149](./decisions/0149-the-types-written-say-whose-method-a-call-is.md)).

1. **The helper** reads one file. For each method call it reports where the value starts (a type, or a function or constant by its path) and the steps from there: a field, what a method gives, or what a value holds (`x?`, `x[0]`, `for x in`). It also reports the types written for functions, fields, constants and aliases. A name it can't explain hides an outer one.
2. **The daemon** joins the files (`cartography/owners.rs`). It finds each type by its path, goes through aliases and through `Arc`, `Box`, guards and the like, and takes the method of the type: its own, then one of a trait it implements.

| The value is | The call is |
|---|---|
| a type of the tree that has the method | sure |
| a trait | sure to the trait's method, `ambiguous` to the one of each type |
| a type of the standard library or of another library | no link, or `ambiguous` to a trait's method of that name |
| a type with `Deref` that lacks the method, or unknown | by name, as above |

- The standard types it knows are a short list (`cartography/std_types.rs`). A missing one only leaves a link unsure.
- Limits for each file: 65,536 types, 4 levels and 4 arguments in a type, 8 steps to a value.
- Checked against the compiler, 99% of the sure links are right, and about 80% of the real calls have one.

### Parts

The code map shows a level between the program and its functions ([decision 0115](./decisions/0115-the-code-map-opens-on-what-changed.md)), in `cartography/parts.rs`:

- A program is a directory with `src/`. Its parts are the files and directories at the top of `src/`, without `lib.rs` and `main.rs`, which only join them.
- Files with the same first word are one part: `agent_mcp.rs` and `agent_stop.rs` are `agent`.
- Tests are left out, by name (`tests`, `test_`, `_tests`), as they use everything.
- A part uses another when any of its symbols has a sure link to one of the other's. An `ambiguous` link counts for nothing.
- What changed is the architecture diff of two commits, by part. In words, it is the titles of the commits between them that touch the part's files.
- The first folders are found as the teams are (`team/suggest`), from links and from files that change together, with no model. A program of a few parts has none. After that the folders are kept: a new part goes where most of the parts it is linked to are, and one that is gone leaves.
- The places from above are kept too (`cartography/places.rs`), so a change to the code doesn't move what the user knows.

## 5. Index storage

In memory only, for each repository, keyed by `(scheme, syn version, blob id)`, dropping the least used. A new tree parses only its changed files, and links are computed again for each tree.

**Reopen if** a cold start takes more than 1 s.

## 6. Performance

`cargo bench -p ruvi-harnessd --bench cartography`, on 2026-12-18 with 4 cores:

| Measure | Target | ruvi-harness (35 kLOC) | Ruvi (124 kLOC) |
|---|---|---|---|
| Blast radius, p99 | 5 ms | 0.08 ms | 0.40 ms |
| One changed file, p99 | 10 ms | 3.7 ms | 8.9 ms |
| Cold index, per 100 kLOC | 1 s | 658 ms | 499 ms |
| Cache, per 100 kLOC | measured | 4.9 MiB | 4.0 MiB |
| Links resolved, ambiguous, unresolved, on 2027-01-01 | | 38%, 10%, 52% | 46%, 8%, 46% |

- Most unresolved names are from `std` and dependencies.
- A miss reopens the parser choice (§1).

## 7. New crates

`syn` `=3.0.12` and `proc-macro2` in the helper, `sha2` in `collective`. All were in `Cargo.lock` already.

## 8. Languages

Rust only in v1. Others are separate proposals.
