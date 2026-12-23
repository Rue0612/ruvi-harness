# Surgical tools design

The library is built in `collective::surgical`. Agents can't call it yet (§6). Code cites the section numbers.

## 1. Shape

Pure functions: the daemon gives the file's text and the symbols of **that same text**, and gets back a short result that is always the same for the same input. No I/O, Git or parser. A symbol past the end of the text is `StaleIndex`, and every edit checks a hash, so a mismatch changes nothing.

## 2. `repo_map`

- One line for each file, then one for each symbol: kind, name and lines, indented by depth.
- Files are sorted by path, symbols by line. You can filter by path prefix.
- 16 KiB by default, 256 KiB at most. Whole files are left out past that, and the last line counts them.
- No hashes: about 70 bytes each, for text the agent hasn't read.

## 3. `read_symbol` and `read_slice`

- `read_symbol(path, qualname, kind?)`: `kind` only when the name isn't unique. Two identical symbols are `Ambiguous`.
- `read_slice(path, start, end)`: lines from 1, both included.
- Up to 400 lines. A longer symbol is refused, with its lines.
- The text comes exactly as it is, so it works as an edit anchor. First line: `TEXT <path> L<start>-<end> sha256:<hex>`. Control characters and spaces in a path are replaced.

## 4. `UNCHANGED`

A read can send `known`, the hash it already has. If it matches, the answer is `UNCHANGED <path> L<start>-<end> <hash>`. The hash covers the exact bytes, not `ast1`, which ignores comments.

**Rejected:** the daemon remembers what it sent and skips by itself. It can't see when an agent's context is compacted, so it could skip text the agent no longer has.

## 5. Edits

An edit replaces whole lines, named by symbol or by line range, and needs the hash of those exact lines.

- Wrong hash: `Stale` and the current hash. The agent must read again.
- Right hash: the new text, with the lines and hash of the new part, so the next edit needs no read.
- The new text is written exactly as given, or not at all. If the old lines end in a line break, the new ones must too (`MissingLineBreak`). Empty text deletes the lines.
- A file can't grow past 4 MiB, the index's limit.
- One edit per call. Plan mode doesn't have this tool.

**Rejected:**
- Match a string (`str_replace`): a short one says nothing about the lines around it.
- Add a missing line break, or write without one: changes the agent's text, or joins two lines.

## 6. Left to do

Put the tools on the MCP socket, read and write worktree files safely, and count `UNCHANGED` in the flight recorder.
