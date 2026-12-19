# Tier 0 surgical tools (Wave 1.2)

Status: library implemented in `collective::surgical` (reads, skips and
anchored edits); daemon and MCP wiring are a later PR.

Sources: `ARCHITECTURE.md` §1 (AST-first progressive reads, `UNCHANGED`
skips, anchored edits) and §3 (Tier 0 native tools);
`docs/memory-design.md` §7 (stable injected bytes, compact at the source);
`docs/cartography-design.md` §4–5 (symbols, spans, per-blob index).

## 1. Shape

Pure functions in `collective`, like the cartography and the output
compactors: the daemon hands in a file's text and the symbols indexed from
**that same text**, and gets back a bounded, byte-stable result. No I/O, no
git, no parser (`AGENTS.md` rule 4). The daemon owns reading files from the
agent's worktree, indexing them, choosing the ledger of the calling session
and exposing the tools over the agent's MCP socket.

The symbols must describe the exact bytes read. The cartography index is per
committed blob; an agent's worktree file may differ. The daemon therefore
indexes the file's current bytes (its blob id is the git hash of the
content, so the per-blob cache still applies) before a symbol read or edit.
A span past the end of the text is refused as `StaleIndex`, and every edit
re-checks a hash, so a mismatch fails closed instead of touching the wrong
lines.

## 2. `repo_map`

One line per file, then one line per symbol: kind, last qualname segment,
line span, indented by qualname depth (a method under its `impl`). Files are
sorted by path and symbols by line, so the same tree always renders the same
bytes. Filter: a path prefix. Budget: `DEFAULT_MAP_BYTES` (16 KiB), capped at
`MAX_MAP_BYTES` (256 KiB); whole files are dropped past it and a trailer
counts what was left out. No hashes in the map: they would cost about 70
bytes per symbol for content the agent has not read.

## 3. `read_symbol` and `read_slice`

- `read_symbol(path, qualname, kind?)`: the symbol's lines. The kind is
  optional when the name is unique in the file; two symbols with one
  identity are refused (`Ambiguous`), never picked by position, as for
  memory anchors.
- `read_slice(path, start, end)`: lines `start..=end`, 1-based; an `end`
  past the file is cut to the last line.
- At most `MAX_READ_LINES` (400) lines per read. A longer symbol is refused
  with its span, so the agent reads the part it needs.
- The text is returned byte for byte (line endings included, no line
  numbers), so it can be pasted back as an edit anchor. Header line:
  `TEXT <path> L<start>-<end> sha256:<hex>`. Control characters and spaces
  in a path are replaced, so a file name cannot add a line or shift a field.

## 4. `UNCHANGED` skips

The hash is `sha256:` over the exact returned bytes, **not** the symbol's
`sha256-ast1`: `ast1` ignores docs, comments and layout, so it would skip
text the agent has never seen.

Two ways to skip, both kept:

- **Stateless:** the caller passes a hash it holds; `Excerpt::matches` says
  whether to answer `UNCHANGED <path> L<start>-<end> <hash>`.
- **Ledger (default):** one `ReadLedger` per agent session remembers the hash
  last returned for each `(path, span)`; the same bytes at the same place
  are sent once. Capped at `MAX_LEDGER_ENTRIES` (1024), least recently used
  first. The agent's `force` flag always sends the text (its own context may
  have been compacted, which the daemon cannot see); the daemon clears the
  ledger on a new session or handoff and forgets a path written by another
  tool.

Rejected: keying the ledger on the request (`symbol` vs `slice`) instead of
the place; the same lines read both ways are the same bytes. Rejected:
skipping when a larger read already covered the lines; it needs range
bookkeeping for little gain.

## 5. Anchored surgical edits

Rule (Rue, 2026-12-19): always the safest option.

One edit per call replaces whole lines of the file's current text, anchored
on the `sha256:` hash of exactly those bytes as last read:

- replace a symbol: `qualname`, optional kind, and the hash of the symbol's
  text;
- replace a line range: `start`, `end` and the hash of those lines.

A hash mismatch answers `Stale` with the current hash (no text), so the agent
re-reads through `read_symbol`/`read_slice`, the one path that applies the
read limits. The result is the new file text plus the span and hash of the
lines the replacement now occupies, so the next edit can chain without a
re-read.

The replacement is written exactly as given or not at all. When the replaced
lines end with a line break, a non-empty replacement must too
(`MissingLineBreak`); an empty replacement deletes the lines. An edit may not
grow the file past the indexer's blob cap (`MAX_EDITED_BYTES` =
`MAX_BLOB_BYTES`), so the file keeps its symbols. Plan mode never offers the
edit tool (`ToolAccess::Write`, ADR 0015).

Rejected, as less safe:

- an exact-string anchor (`str_replace` style): a short unique string proves
  nothing about the lines around it, while a region hash proves the agent
  saw every byte it replaces;
- adding a missing final line break, or inserting the replacement as given:
  the first silently changes agent output, the second joins two lines.

Kept, same safety either way (listed for Rue): `Stale` returns the hash
only, not the current text; one edit per call, not an all-or-nothing batch.

## 6. Left for the wiring PR

Tool schemas and names on the agent MCP socket, where `force` lives, reading
worktree files through the confined path guard, writing edits back, and
counting `UNCHANGED` skips in the flight recorder (Wave 3.3 benchmark).
