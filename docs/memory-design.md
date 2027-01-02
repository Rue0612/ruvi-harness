# Memory design

Accepted, 2026-12-17 (Ruvi decision 0027), and on by default since 2026-12-29 ([decision 0103](./decisions/0103-memory-is-on-by-default.md)). It fixes what is hard to change once data is on disk. The daemon opens each project's memory and records test results in it, and agents read the notes in it (§6). Code cites the section numbers. The first text, with the source check and the options in full, is in Git: `git show 7035dfe^:docs/memory-design.md`.

## 1. Sources

Checked on 2026-12-16 against the full text.

| Source | What it shows | How we use it |
|---|---|---|
| Titans, [arXiv:2501.00663](https://arxiv.org/abs/2501.00663) | A neural memory updated by surprise | Only as an analogy |
| A-MEM, [arXiv:2502.12110](https://arxiv.org/abs/2502.12110) | Small linked notes beat other memories | Small notes, linked by the code graph and not by a model |
| Zep, [arXiv:2501.13956](https://arxiv.org/abs/2501.13956) | Two times for each fact: when it was true, and when it was learned | True for a Git tree, learned in the event log |
| FadeMem, [arXiv:2601.18642](https://arxiv.org/abs/2601.18642) | Decay by use and age, 45% less storage | The curve. Its values were tuned on chat, so they're only a start |
| FSFM, [arXiv:2604.20300](https://arxiv.org/abs/2604.20300) | Four kinds of forgetting | The kinds. Its security result says nothing about prompt injection |
| The Complexity Trap, [arXiv:2508.21433](https://arxiv.org/abs/2508.21433) | Hiding old output works as well as model summaries, at half the cost | Compact output with no model |
| Factory, "Evaluating context compression" (2025) | Summaries lose track of which files changed | `TaskCapsule` tracks files exactly. The vendor ran the study itself |
| Anthropic, prompt caching docs | Changing the prefix breaks the cache. Cache reads cost 0.1x | Keep the prefix stable |
| Cim, Topcu, Kandemir, "Break Later or Never" (preprint, 2026) | Rewriting history breaks the cache | Same |
| Chroma, "Context Rot" (2025) | Long inputs make models less reliable | Background |

None of them measured coding agents, so any gain has to be measured (§8).

## 2. Why Ruvi decision 0017 changed

1. Agents run outside the harness and own their context, so we can't clear old results from it.
2. Clearing them would also break the prompt cache.
3. The evidence is weaker than 0017 says.
4. 0017 had no trust model: clients could declare their own trust.

## 3. Storage

One text file per note, an append-only event log, and an index that can be rebuilt. In `<data-dir>/repos/<repo_id>/memory/`, shared by the repository's worktrees, never inside a repository or a sandbox. Directories are `0700`, files `0600`.

- **`notes/<note_id>.md`**: Markdown with TOML frontmatter (`+++`): id, title, task, anchors, origin and created `seq`. Written once, never edited, only deleted.
- **`events/<segment>.jsonl`**: `{"v":1,"seq":N,"at":<unix ms>,"kind":"..."}`. Ids and hashes only, never text or output, so deleting a note never rewrites the log. Its size does: from 32 MiB on it loses old results of commands ([decision 0142](./decisions/0142-the-memorys-log-has-a-limit.md)). Each append is `fsync`ed, and a broken last line is dropped.
- **State comes from events:** `candidate`, `promoted`, `quarantined` or `invalidated`, and strength. One appended line changes it.
- **One writer:** the daemon, or `collective` when no daemon runs, behind a lock file.
- **The log orders, the note holds the text.** A note with no `created` event, or an event with no note, is reported and ignored.
- **The index** is in memory and never migrated.

Versions follow Ruvi decision 0026: `format.json`, one migrator per step, a backup in `memory.v<N>.bak/`, a newer version is refused and left as it is, and unknown fields are refused. A purge must also reach the backups, so the first migrator adds that. Hashes carry their type (`sha1:`, `sha256:`), so a new hash isn't a new format.

**Sharing** is always your step:
- Backup: copy the directory.
- `collective memory export <dir>` writes `user` and promoted notes, for example to `.ruvi/memory/`.
- Notes found in a repository are read as `repo`: never trusted until you adopt them. Their hashes show whether they still match the code.

**Why files:** there are only thousands of small notes. You can read and fix a file, copy it, and delete it for real. Claude Code and Codex do the same.

**Rejected:**
- One JSONL log with everything: purging a secret means rewriting it.
- SQLite as the source: C code, deleted text can stay on disk, copying a live database can corrupt it, and nobody can read a note without a tool. Tools that use it have far more data.
- `redb`: a new dependency and an opaque file.

**Reopen if** events pass 100 MB per repository, or the index takes more than 1 s to build. Then add SQLite or `redb` as an index only: rebuilt automatically when it's behind, and deleted after a purge.

## 4. Trust

**The daemon decides trust from where a request comes from.** No request has a `trust`, `provenance`, `author` or threshold field, and one that does is refused.

| Comes from | Origin | Trusted |
|---|---|---|
| Something you did in Ruvi | `user` | yes |
| Something the daemon ran or computed | `derived` | yes, for the tree it saw |
| An agent's own MCP socket | `agent` | no |
| Repository files | `repo` | no |
| `collective` with no daemon | `local_tool` | no |

1. An agent's note is seen only by agents of the same task, labelled `untrusted agent note`, until it's promoted (§5) or you confirm it. A note from a repository waits the same way ([decision 0159](./decisions/0159-containing-self-replicating-prompts.md)).
2. Repository rules are quoted with path and lines. That gives the agent nothing it couldn't read already.
3. Notes are data, not instructions, and always show their origin. A model may still obey one, so rule 1 limits who sees it.
4. A note with a secret is refused.

**Forgetting for safety,** started by the daemon and never by an agent:

| When | What |
|---|---|
| Canary fires | Every note of that agent session is quarantined. It is purged when you say so. One you never kept is also purged after 7 days with activity without an answer ([decision 0154](./decisions/0154-notes-of-a-stopped-agent.md)) |
| You stop trusting a repository | You purge the notes of all its agents, with one answer |
| You forget a note, or those of one chat | Purge |

A purge really deletes. The log keeps only the `seq`, the reason and a hash.

**Reopen if** agents must share notes between tasks without you. Then it's an opt-in for each repository in your config.

## 5. Anchors, surprise, promotion and decay

**Anchors** tie a note to code:
- `file { path, blob }`
- `symbol { path, qualname, kind, hash }`, from the [code index](./cartography-design.md)
- `repo`: no code. Always decays.

**Valid** means every anchor's hash matches in the tree being asked about. There's no time range, because Git history is a graph. A mismatch adds an `invalidated` event, and the note can be valid again on another branch.

**Surprise** is how unlikely a result was: `-log2 P`, with `P = (same results + 1) / (all results + 2)`, over the last 32 for that key. The daemon measures it, never an agent:
- A test: key `(cmd, anchors)`. The log has the hash of the command and of the files (`HEAD` and every change). A run that tested nothing, didn't end or saw the files change isn't recorded. After 20 passes, a failure is about 4.5 bits. A failed run also logs the hash of each failed test's name, up to 32 of them; with more, everything broke and it tells nothing of one test.
- An edit that breaks a test outside its blast radius. Not built: many links of the code graph aren't resolved, so "outside" would often be wrong.
- You reject a proposal: always above the limit. Not built: a note you leave out is deleted, with nothing kept of its text.

**The note of a broken test** is written by the daemon, with no model, when a test that used to pass fails with 3 bits or more. It says which tests failed with a change in which 1 to 3 files. It never says that the change is the cause, since code accepted before may be. It is anchored to the tests and promoted at once. What a test run prints is under the agent's control, so the note names only files and functions of the code you accepted. A test in a file that the agent changed is left out, and so is a name that fits two functions.

**Promotion** to other tasks needs a linked event with 3 bits or more, and anchors that match now. An `agent` note also needs you to confirm it. One that gives an exact place or a command that worked needs only your yes and anchors that match, never the 3 bits ([decision 0103](./decisions/0103-memory-is-on-by-default.md)). An overview never passes this way, and neither does a place that the code map finds by name.

**Decay** follows FadeMem: `v = v0·exp(-λ·t^β)`, `λ = λ_base·exp(-μ·I)`, and each use adds `Δv·(1 - v)`.
- `v0 = min(1, surprise / 8 bits)`.
- Time is days with activity. Code gets old when it changes, not when you're on vacation.
- Importance `I` comes from distance in the code graph, uses and recency. It is 0 for now, because the code graph resolves too few links. A day on which an agent read a note counts as one use ([decision 0142](./decisions/0142-the-memorys-log-has-a-limit.md)).
- A note goes away below `ε`, or after `T_max` unused days (90). The daemon looks when it opens the memory. `user` notes only rank lower, and a quarantined note waits for your answer (§4).
- Decay never makes a note valid or invalid.

Memory on or off, the token budget and the disk limit are in your config, for each repository. The rest are constants, changed only when the benchmark says so. Nothing comes from a client, an agent or a repository.

## 6. How agents read memory

- Each agent has its own MCP socket in Zone A, so it never says who it is.
- `memory_search { query }`: valid notes for the current tree, up to 4 KiB. A path, a symbol or a note's id also goes in `query`, so there is no `anchors`: one parameter costs fewer tokens in every conversation. Words only, and a word that few notes have counts more.
- `memory_propose { title, text, at, command? }`: adds an `agent` note, in Build only, and in the project's chat ([decision 0157](./decisions/0157-notes-in-the-projects-chat.md)). `at` names 1 to 8 places, each a path or a path and a symbol. `command` is a `cargo` test command that the daemon saw passing. The daemon refuses a secret, a place that isn't there and a sixth note while five wait.
- `output_read { handle, range? }`: the full text of a compacted output (§7).
- One small block of titles goes before the first message of a conversation, after the rules, up to 2 KiB and with no dates. Never during a session. Only notes that fit the message: it names their file or symbol, or has at least two words and half of such a name. With none, the agent hears nothing about notes. The project's chat is about all of the project: it gets the others too, after those that fit.
- "Valid" is checked in the agent's files as they are now, its changes included. When they can't be read, no note is given.
- You read them all in a window, where you also change and delete them ([decision 0103](./decisions/0103-memory-is-on-by-default.md)). None of that is a tool of an agent.
- Tool schemas are sorted and fixed, so the prompt prefix doesn't change.

**Rejected:**
- Notes in every prompt: spends tokens each turn.
- Tools only: the agent doesn't know memory exists.

**Reopen if** agents rarely search when a note would have helped. Then add notes for files just read, at the end of the prompt.

## 7. Saving tokens in the agent's context

- **Stable text:** the same input gives the same bytes.
- **Compact at the source:** tools return a short result and a handle. The full text stays in the daemon, for `output_read`.
- **Exact files:** `TaskCapsule` tracks what changed.
- **Native agent (v3):** clear old results only in batches, and only when that saves more than rewriting the cache costs.

## 8. Measuring

Priorities: security, then tokens, then speed.

`:HarnessStats` shows, and the daemon records for each turn, only on your machine: input, cache read, cache write and output tokens, with their source (`proxy`, `driver` or `unknown`, never a guess), bytes added by the harness, `output_read` calls, and wasted calls (denied, failed or repeated).

**Benchmark:** fixed commits, prompts and tests, some repeated in the same repository, several runs each. It compares a plain agent, the harness without memory, capsules only, and everything. A difference smaller than the normal variation proves nothing.

1. **Security, no exceptions:** no note served for the wrong tree, no agent note in another task without promotion, purged text in no byte on disk, and an "ignore previous instructions" note never becomes `user`.
2. **Tokens:** half the cost-weighted input tokens per solved task, solving just as many. Notes must also save something by themselves on repeated tasks, or they are tuned until they do.
3. **Speed:** with 100 simulated agents, tool calls answer in 50 ms at p99, and the index builds in 1 s.

**Command shims** are in [`command-shims-design.md`](./command-shims-design.md). A forbidden command gets one fixed line, never a silent rewrite.

**Not planned:** a language made for AI, like SimPy ([arXiv:2404.16333](https://arxiv.org/abs/2404.16333)). It saves 10 to 13%, and models don't know it.

## 9. Left open

Ranking, layout of the first block and CLI commands.
