# Walkthrough design

Decided, 2026-12-18. The review and its map are built. The agent explains each review ([decision 0068](./decisions/0068-the-agent-explains-its-review.md)), also as steps (section 5); a question about one node is built in the daemon, not in Ruvi yet. Code and Ruvi's decisions cite the section numbers.

## 1. Limits from Ruvi

A flow has up to 64 nodes, 128 edges, 12 filters and 8 tags. Texts: 512 characters in a body, 80 in a title, 32 on an edge. The harness checks them before sending.

## 2. The review

1. **Trees:** from the agent's last review, or from `merge-base` the first time, to its new checkpoint.
   The daemon keeps in the chat how far you finished or cancelled its reviews, so this also holds after you close Ruvi. A review still open then opens again with its chat, on the same line, unless a turn of the agent runs: that turn ends in the review.
2. **Proposed files:** as they are if your text is still the one the agent started from, by SHA-256. A file you also changed is joined with yours first ([Collective, §8](./collective-design.md)). The review names each function both sides changed, and marks it as a risk on the map. A file that can't be joined is listed with the reason, to copy by hand from the worktree. When you accept another review, this one is joined again and updated in place. If that fails, or leaves no file to propose, the map and the chat say that the review is stale, its proofs wait, and `r` joins it again.
3. **Edits:** the whole new text. Ruvi finds the changes itself.
4. **Never proposed,** only listed with the reason: binary or too large files, symlinks and submodules, and a deleted file that you changed ([decision 0076](./decisions/0076-a-review-holds-deleted-files.md)).
5. The daemon prepares it. The plugin checks step 2, asks the daemon to join (`review/join`), calls `review/propose`, then opens the map.
6. It runs after a chat turn when `write_policy` is `"review"`.

Good to know:
- A review has up to 200 files and 6 MiB of text (Ruvi's messages stop at 8 MiB). The rest is listed as "the review is full".
- An open file with CRLF is listed, to be copied by hand: Ruvi uses `\n`, so every line counts as changed by you.
- If you reject part of a file, its next changes are still reviewed, without the rejected part. If the agent does the same lines again, the review has them, and shows the rejected parts of that file that are still in its work ([decision 0124](./decisions/0124-rejected-lines-done-again.md)). The same goes for a new turn while an earlier review waits.
- Lines that you changed yourself and the agent changed too are listed, to be copied by hand.
- A deleted file goes to the trash when you finish, if you accepted it. A rename is a new file and a deleted one.

**Rejected:**
- A three-way merge into your text: can merge wrong without anyone noticing.
- Small edits from a diff crate: a new dependency, and you'd see no difference.

## 3. The map, at 0 tokens

**Nodes:** one for each changed, added or removed symbol, one for each other file, one for each deleted file with all its symbols, and a summary that opens the map. The summary counts groups, files left out, symbols that depend on the change, and names it couldn't resolve. Over 64 nodes, symbols join by file, then by directory. A file where only comments or format changed gets one `tip`.

**Groups:** the first rule that matches wins.

| # | Group | Rule |
|---|---|---|
| 5 | Tests & Docs | `tests` in the name, `tests/`, `benches/`, `docs/`, `_tests.rs`, `.md` |
| 3 | API / Contracts | Traits and their `impl`, `.toml`, `.json`, `.yaml` |
| 4 | UI / Presentation | A folder in `UI_PATH_SEGMENTS` (`ui`, `tui`, `view`, `theme`...) |
| 1 | Data / Types | `struct`, `enum`, `union`, `type`, `const`, `static` |
| 2 | Core Logic | The rest |

Inside a group, a symbol comes before the ones that use it. The index doesn't know what is `pub`, so a public function is in Core Logic. Security limits can't be seen in syntax, so they have no group.

**Risk** only for:
- a removed symbol or file that something still uses, or moved code that an old caller no longer finds
- a changed symbol with 10 or more uses (`HIGH_FAN_IN`)
- a removed test, unless it only moved
- a new or changed function with no test found that reaches it ([reviewer](./reviewer-design.md), §1)
- new use of processes, network, file writes or environment variables, outside tests
- a line that brings in invisible characters, or a file with one in its name. The node opens with the lines and the codes (`U+202E`). A line outside every changed symbol, such as a comment, gives its file a node. A line the file already had doesn't count, nor what makes an emoji
- a file that can run once you accept it, by the table below, and `deny.toml`

**What runs once accepted.** The node opens with when it runs, and the summary opens with the names of these files, except scripts. Names count in any case, because some file systems ignore it.

| Runs | Files |
|---|---|
| At the next build, which rust-analyzer can start by itself | `build.rs`, a build script the manifest names, the sources of a procedural macro's crate outside its tests, also when only its `crate-type` says that it is one, and the library file that its manifest names |
| Chooses what a build runs | `Cargo.toml`, `Cargo.lock`, `rust-toolchain`, `rust-toolchain.toml`, `.cargo/` |
| Names commands for rust-analyzer | `rust-analyzer.toml`, `.rust-analyzer.toml` |
| At the next commit | `.githooks/`, `.husky/`, `.pre-commit-config.yaml` |
| When VS Code or an editor made from it opens the project | `.vscode/` |
| When an AI agent starts here | `.claude/`, `.codex/`, `.gemini/`, `.agents/` and its older names, `.mcp.json` |
| Read as orders by AI agents | `AGENTS.md`, `AGENTS.override.md`, `CLAUDE.md`, `CLAUDE.local.md`, `GEMINI.md` |
| On the CI server after a push | `.github/workflows/`, `.github/actions/` |
| Only when something calls it | shell scripts, `Makefile`, `justfile`, a file that opens with `#!` |

- Other code runs when you run the project, so it isn't in the table: marking everything would mark nothing.
- Not seen: what a build script or a macro takes from other files and crates.
- When directories don't all fit, the ones with a risk stay.

**Edges** go from what is needed to what needs it: "used by", "implemented by", "verified by". Only a sure link is an edge. An unsure one is words in the box of what may need the other: "May use Disk::save or Tape::save: only the name says so." ([decision 0150](./decisions/0150-only-a-sure-link-is-drawn-in-a-review.md)). Edges to a risk are red. Over 128, edges between groups go first.

**Filters:** Added, Changed, Removed, Risks. It always opens as a map, a small one too: the review is answered there (Ruvi decision 0061).

**Second line of a box:** the kind of change, in its color (`+ new fn`, `~ changed`, `− removed fn`, `− removed file`), then what needs a look: `can run` (Ruvi's mark on a change, [0126](./decisions/0126-what-needs-you-is-one-card.md)), `invisible characters`, `no test`, `Not explained`. It shows without opening the box, and above what the agent says. The first box has the size of the change and how many files can run.

**Text:** the facts that help to decide, one per line, like "2 callers outside this change, 1 not for sure." The first box ends with how many names the map could follow in the code (one exact target), out of all it saw. A symbol that only moved says from where or to where, and gets no test signal. A deleted file says how much of its code is now elsewhere, and where. The title has the lines. A node points to the lines of its symbol; a removed one, to its lines in the old text.

**Actions:** ask (`r`), request a change (`e`) and explain (`x`), when Ruvi can show the answers.

## 4. Pointing at a change

A review target has the first and last line of the symbol (Ruvi decision 0028), and Ruvi finds the changes itself. A node about a whole file has only the file. A Ruvi older than decision 0061 ignores the lines.

The id of a node has the path and the name of its symbol. When Ruvi would not take that (80 characters, no control characters), it has a hash of each instead, so ids stay unique and the same.

**Rejected:** computing Ruvi's diff here. It breaks silently when Ruvi changes its own.

## 5. Explanations

**Of the whole review** (`review/words`), by itself when it opens, unless `explain_reviews` is off:
- One turn of the agent that did the work, with a numbered list of the nodes and no code: its session already has it. It answers one line per node, and one for the whole change.
- It is asked for complete sentences in everyday words, as you would tell a colleague who has not seen the code.
- What has no text then, or a refused one, is asked about once more, in one turn with only those nodes. What still has none says `Not explained` on the second line of its box ([0151](./decisions/0151-what-the-agent-left-out-is-asked-once-more.md)).
- The same answer tells the work as steps, after the texts: `When: ` something happens, then a `Step` line for each thing that follows, with the numbers of its nodes, and a `Group: ` for what has no order. They go to Ruvi as the `paths` of `ui/flow/update`, which name only ids ([0155](./decisions/0155-the-agent-tells-its-review-as-steps.md)).
- Each line is checked alone, as below, and cut at 280 characters. A bad one counts as left out. Numbers that name no node are dropped.
- The text goes before the harness's facts, never in their place: it is cut to the room they leave. It starts with "The agent says:" and is one paragraph; the facts follow an empty line, under "Checked, not from the agent:".
- The test that judged the work is not in the list.
- The chat and the map's first box say what it cost. It counts on the spending limits. When the first turn fails, the chat says why, and every node keeps its facts and is marked. A cancelled turn, a reached limit or a plan that ran out is not followed by a second one.
- A review that opens again after Ruvi closed shows what was kept (§6) and never asks.

**Of one node** (`review/explain`), only when you ask:
- **The author answers,** in its own session and in Plan mode, with every tool denied. It waits for the current turn, and you can cancel (`review/explain_cancel`).
- It gets the node, the symbol's text before and after, and your question. It should answer in two sentences with no code.
- The answer isn't trusted: one paragraph of up to 512 characters. Code blocks, control characters or a secret refuse it. Its origin is always `agent`.

**Rejected:**
- A second session of the agent: doesn't know why it made the change, and pays for a new start.
- A direct API call: subscriptions have no key.

## 6. Explanation cache

- **Key:** SHA-256 of the scheme, prompt version, agent, its config, symbol, `ast1` before and after, and `ast1` of its direct neighbors. A change in any of them asks again.
- **Where:** `<data-dir>/repos/<repo_id>/explanations/<key>.toml`, up to 2048 per repository, least used out first. Purged with the repository's memory.
- The explanations of a whole review are one answer, by agent, commits and question.
- An answer nobody used for `saved_chats_days` is removed, and `0` keeps none of a whole review.
- An answer to your own question is not cached.

**Rejected:**
- The whole tree in the key: any edit would miss.
- Memory only: every restart would pay again.

## 7. Configuration

`explain_reviews` (on) has the agent explain each review. The numbers are constants.

**Goal:** the map is ready 100 ms after the checkpoint, for up to 20 files.

## 8. Reopen if

Too few nodes land in API / Contracts. The parser could then report `pub`.
