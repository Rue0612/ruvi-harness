# Tier 0 surgical tools (Wave 1.2)

Status: library implemented in `collective::surgical` (reads, skips and
anchored edits). `read_slice` and `read_symbol` are served on the agent's
MCP socket, and so are the edits, `edit_symbol` and `edit_slice`, and
`repo_map`.

Sources: `ARCHITECTURE.md` §1 (AST-first progressive reads, `UNCHANGED`
skips, anchored edits) and §3 (Tier 0 native tools);
`docs/memory-design.md` §7 (stable injected bytes, compact at the source);
`docs/cartography-design.md` §4–5 (symbols, spans, per-blob index).

## 1. Shape

Pure functions in `collective`, like the cartography and the output
compactors: the daemon hands in a file's text and the symbols indexed from
**that same text**, and gets back a bounded, byte-stable result. No I/O, no
git, no parser (`AGENTS.md` rule 4). The daemon owns reading files from the
agent's worktree, indexing them and exposing the tools over the agent's MCP
socket.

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

**Decided (2026-12-19, always the safest option): the agent asks for the
skip.** A read takes an optional `known` hash; when it equals the current
text's hash (`Excerpt::matches`), the answer is the single line
`UNCHANGED <path> L<start>-<end> <hash>`. Without `known`, the text is always
sent.

Rejected: a per-session ledger in the daemon that remembers what it returned
and skips on its own. It saves tokens without the agent's help, but the
daemon cannot see an external agent's context being compacted, so it would
answer `UNCHANGED` for text the agent no longer holds, and the agent could
then edit lines it has not seen. With `known`, the agent at least states that
it holds that exact text.

## 5. Anchored surgical edits

Rule (2026-12-19): always the safest option.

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

**Decided (2026-12-23): two tools, `edit_symbol` and `edit_slice`,** so each
schema takes only its own fields and a call that mixes them is refused before
it runs. Rejected: one `edit` tool taking either target.

Kept, same safety either way: `Stale` returns the hash
only, not the current text; one edit per call, not an all-or-nothing batch.

## 6. Wiring

**Reads (served).** The path is confined to the worktree with the path guard
(no `..`, no link out, no `.git`), the file is read by `head -c` in the
agent's own Zone C, never by the daemon, and `read_symbol` takes its symbols
from the confined parser helper over those same bytes. A file that is not
UTF-8, or is larger than the helper takes, is refused, so a hash is always of
the file's real bytes.

**Edits (served).** The file is read again through the same confined path,
the edit is checked against its current text, and `tee` writes the new text
in the agent's own Zone C, never the daemon: the kernel keeps the write
inside the worktree whatever links the path goes through. The file is then
read back, and the answer gives the new lines' hash only when it holds
exactly the edited text. Plan mode never edits. Rejected: the daemon writing
the file after the path check, since a link swapped between the check and
the write could send it outside the worktree.

**Map (served).** **Decided (2026-12-23): the worktree as it is now.** The
commit the worktree sits on is indexed from git's objects through the shared
per-blob cache; the Rust files `git status` shows changed are read again in
the agent's Zone C and indexed from those bytes, and deleted ones leave the
map, so it agrees with `read_symbol`. Files that cannot be indexed are
counted on the map's last line; more changed files than `git status` lists
is refused. A map past its budget names the `after` path of the next page.
Rejected: the last commit only (misses the agent's own uncommitted work),
and indexing every file on each call (slow on large trees).

Left for a later PR: counting `UNCHANGED` skips in the flight recorder
(Wave 3.3 benchmark).
