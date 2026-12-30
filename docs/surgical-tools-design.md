# Surgical tools design

Built in `collective::surgical`. Agents call `repo_map`, `read_symbol`, `read_slice`, `edit_symbol` and `edit_slice`. `find_uses` (§8) is built there from the graph of the [cartography](./cartography-design.md). `list_files`, `search_text` and `create_file` (§7) are in the daemon. Code cites the section numbers.

## 1. Shape

Pure functions: the daemon gives the file's text and the symbols of **that same text**, and gets back a short result that is always the same for the same input. No I/O, Git or parser. A symbol past the end of the text is `StaleIndex`, and every edit checks a hash, so a mismatch changes nothing.

## 2. `repo_map`

- One line for each file, then one for each symbol: kind, name and lines, indented by depth.
- Files are sorted by path, symbols by line. You can filter by path prefix.
- 16 KiB by default, 256 KiB at most. A project whose symbols don't fit is answered whole, with less detail: every file with its number of symbols, else every directory with its counts. The agent then asks for the part it needs. Only a call with `after` gets a page of files, and its last line names the `after` path of the next one.
- No hashes: about 70 bytes each, for text the agent hasn't read.

**Rejected:** the first page of files when they don't all fit, as it was before. In this repository it cost 16 KiB and showed 32 of 822 files, the first in the alphabet, and the whole map took 27 pages.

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
- One edit per call. Plan mode refuses edits.

**Rejected:**
- One `edit` tool for symbols and lines: with two, a call that mixes their fields is refused.
- Match a string (`str_replace`): a short one says nothing about the lines around it.
- Add a missing line break, or write without one: changes the agent's text, or joins two lines.

## 6. Files

- **Path:** inside the worktree only. No `..`, no link that leaves it, no `.git`.
- **Read:** `head -c` in the agent's Zone C, never the daemon. A file that isn't UTF-8, or is too large, is refused.
- **Edit:** the file is read again and checked, then written in the agent's Zone C: `tee` fills a temporary file next to it (`mktemp`, same mode), and `mv -f -T` renames it over the file, so a write that stops partway leaves the file as it was. It's read back, and the answer has the new hash only if the text is exactly right.

- **Map:** the code as it is now. The commit the worktree sits on is indexed from git's objects, with the shared cache. Rust files that `git status` shows changed are read in the agent's Zone C and indexed again; deleted ones leave the map. Files that can't be indexed are counted on the last line. If `git status` can't list every changed file, the map is refused.

**Rejected:** the daemon writes the file after checking the path. A link swapped in between could send the text outside the worktree. For the map: the last commit only (misses the agent's own changes), and indexing every file on each call (slow on large trees).

## 7. `list_files`, `search_text` and `create_file`

For agents that run without a terminal and file tools of their own. All three stay in the worktree, and what the agent asks for runs in its Zone C.

- `list_files(path?)`: one path per line, as the files are now. It has what git tracks and new files git doesn't ignore. A name that can't be shown on one line is only counted.
- `search_text(text, regex?, path?)`: `path:line:text`, found by `git grep` in those same files. The text is literal unless `regex` is true. Binary files and links are skipped, and long lines are cut.
- `path` is one file or directory, never a pattern. Long answers continue with `output_read`. A search that hits the time or size limit is an error, never a partial answer.
- `create_file(path, text)`: a new text file and the directories it needs. The text goes to a temporary file, and `ln -T` gives it its name, which fails if anything has that name, even a broken link. It's read back, and the answer has the lines and hash that `edit_slice` takes.
- `create_file` refuses what the review could not show: a path git ignores, text with a NUL, a name with invisible characters. The daemon's own git judges the path, the one that saves the agent's work, so `.git/info/exclude` counts too. Plan mode lists it but doesn't run it ([0104](./decisions/0104-plan-mode-has-the-same-tools.md)).

**Rejected:**
- `create_file` with an overwrite option: `edit_slice` already changes files, and only text the agent has read.
- `mv -n` to give the name: on some systems it succeeds without doing anything when the name is taken.
- `git grep --untracked` alone: it skips tracked files that match an ignore rule.

**Left to do:** counting `UNCHANGED` in the flight recorder.

## 8. `find_uses`

"Who uses this?", for before a change. The review asks the same graph the same question after it.

- `find_uses(path, qualname, kind?, depth?)`: the file and lines of each function or type that uses the symbol, without its text. `depth` is 1 by default and 3 at most, as far as a review looks.
- It answers for the files as they are now, the agent's own uncommitted work included: the links of the last commit, with every changed file read again. If git's list of changes was cut, it refuses, because an old use could look current.
- A user found only through a guess ends in ` ?`. No user found "proves nothing", and the answer says so. Files that could not be indexed are counted.
- `use` lines aren't listed: they belong to no symbol.
- Measured on 130 symbols of each project, only names defined once: the answer has 128 of the 133 files that name the symbol in ruvi-harness, and 155 of 164 in Ruvi. Half of the answers are under 200 bytes, 90% are under 650, and one takes about 0.3 s with nothing cached.

This says nothing yet about the tokens an agent saves. Only a run with a model can.

**Rejected:**
- The lines of code of each use: `read_symbol` gives those that matter, and `search_text` gives all.
- `rust-analyzer`: it runs build scripts and macros, which are repository code ([cartography](./cartography-design.md) §3).
