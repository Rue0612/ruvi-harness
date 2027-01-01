# Reviewer design

Decided, 2026-12-23 ([decision 0010](./decisions/0010-reviewer-proves-findings.md), and [0135](./decisions/0135-keys-that-look-for-problems.md) for how it looks). Built: the signals of §1, except the rows marked "later", the pairing of §2, and §3 to §5.

## 1. Signals, at 0 tokens

Always on, in the changed symbol's own node.

| Signal | How | Shows as |
|---|---|---|
| No test found that reaches a changed function | Follow the calls of every test in the new graph | `no test` on the box, and in the Risks filter |
| Red→Green tests that reach it | The same walk, plus the proofs | Fact, later |
| New use of processes, network, file writes or environment variables | Names in the new code and not in the old, against a fixed list | Risk |
| New `unsafe`, or a changed signature or `pub` | The parser helper must report them first (new wire version) | Risk, later |

- The graph goes by name, so the text says "no test **found**". It can't see a test that runs the program as a process, or a function passed as a value.
- "No test found" is not red: it is so common that red would stop meaning a risk.
- A test that reaches a function only through an ambiguous name is said to be uncertain, and isn't a risk. `main`, and trait methods with no caller in the graph (such as `fmt`, which `std` calls), get no signal.
- New access goes by name too, for `std`, `tokio` and `async_std`. A wrapper in another crate or a macro body isn't seen, so it's a hint, and the sandbox is the guard. In tests it's a fact.
- Callers outside the change stay a fact. As a risk, they would mark 14 of the 17 functions with a signal in ruvi #160.
- It can't see intent: wrong code with a test that agrees passes.

## 2. Code that only moved

A symbol's hash doesn't include its path, so it survives a move. The diff compares by path, where a move looks like one removal and one addition, and then pairs them by hash.

A moved function is skipped only when all of this is true:
- No other symbol has the same hash.
- Its names, with imports expanded, still lead to the same symbols and leave the same names unresolved. The same text can mean something else in another module.
- No name is ambiguous.

If only its visibility changed, like `fn` to `pub(super) fn`, the reviewer gets just the signature. That needs a second hash without visibility from the parser helper. Until then it gets the whole function.

`use` lines and other text outside symbols are always read. The review counts what it skipped. In two real refactors, before the name check:

| PR | Functions new or changed by path | Same hash | Only visibility changed | Left to read |
|---|---|---|---|---|
| ruvi #88, files split | 360 | 266 | 93 | 1 |
| ruvi #87, folders moved | 500 | 487 | 0 | 13 |

A refactor must keep its tests. The `tests` gate runs them on the new code. A removed test is a risk, and a test made weaker shows as **No proof**, because it also passes on the old code.

## 3. Mutation testing, on demand

Press `t` anywhere on the review map, or choose **Test the tests** in its right-click menu. The harness replaces the body of each changed function with a simple one, and runs only the tests that reach it. The parser helper picks the bodies from the return type:

| Returns | Bodies tried |
|---|---|
| Nothing | `()` |
| `bool` | `true`, `false` |
| An integer | `0`, `1` |
| A float, `&str`, `Option` | `0.0`, `""`, `None` |
| `Result<()>`, other `Result` | `Ok(())`, `Ok(Default::default())` |
| Anything else owned | `Default::default()` |

Other references, pointers, `!` and `impl Trait` get none, and neither does a body that already is the replacement. The helper only names a body from that list, never sends code.

| With the broken body | Shows as |
|---|---|
| A test fails | `tests protect it` on the box |
| Every test passes | Risk, and `no test notices` on the box |
| It doesn't build | Not counted |
| Stopped by the time limit | Unfinished |

- A test that doesn't pass before anything is broken proves nothing, so it isn't used.
- A function no test reaches is already a risk (§1), so it isn't broken.
- It costs one build for each broken body. `max_mutated_functions` limits a run, and the first box says how many functions were left out.
- It runs in Zone C, in its own worktree and build directory. Git writes each broken file, so a link planted by a test is never followed.

## 4. The model

Press `f` anywhere on the review map, or choose **Find problems with another AI** in its right-click menu. A question lists the agents, with their models and sites. Nothing is sent before you pick one, and "Not now" is selected.

Each part is one turn, with no tools:
- **It gets** your goal, the signals, the diff without tests, and the lines that call the changed code. It never gets the author agent's summary, which could argue for its own change.
- **It isn't sent** a part with a secret: a text that looks like one, or a value that the `.env` or `.envrc` of the project or of the agent's worktree keeps secret. The question and the first box say how many were left out. When one of these files can't be read with certainty, there is no search.
- **Nor is it sent** tests, documents, code that only moved, and lock files such as `Cargo.lock`, which nobody writes.
- **It answers** with up to five findings: file, line and one sentence. With it comes a short test, if the AI can write one (§5).
- **Before each part,** you see the estimated tokens and the hosts the agent can reach.
- **A long change** is read in parts, the riskiest functions first. `max_search_tokens` limits each part, a long piece of code is split to fit, and `f` then goes on with what was not read.
- **It can't be stopped** once it began: it is a single turn, with a time limit.
- **The limit** on what it reads and the single turn bound the cost. The agent's own spend cap (decision 0008) is only checked between turns.

Estimated tokens to read, at 3.5 bytes each, give or take 30%:

| PR | Only the risky functions | Diff without tests, plus callers | Whole changed files |
|---|---|---|---|
| ruvi #168 | 300 | 1,300 | 31,000 |
| harness #90 | 1,900 | 7,500 | 33,000 |
| harness #93 | 3,800 | 8,100 | 26,000 |
| ruvi #160 | 7,000 | 19,500 | 128,000 |

The agent's own prompt and its answer come on top, and the question says so. They were not measured with a real model yet.

## 5. Proof

When the search ends, the harness runs the tests by itself, at 0 tokens (`review/prove`). The findings show before it, as "not proven". Each test goes in a module at the end of its finding's file, in a scratch worktree of its own.

The harness runs each finding's test twice on the new code and, only if it fails there, twice on the old code.

| Old code | New code | Shows as |
|---|---|---|
| Passes | Fails at an assertion or a panic | **AI: a test fails now**: the change altered this behavior |
| Doesn't build | Fails at an assertion or a panic | **AI: a test fails**, weaker: only the model says what was expected |
| Fails | Fails | **AI: not from this change** |
| Any | Passes | Left out, and counted on the first box |
| Any | Doesn't build, or stopped by the time limit | **AI: maybe a problem** |

A finding without a test, or with two different results on the same code, is a suspicion too.

**A failing test isn't a bug yet.** At Meta, 8 of 41 reported ones were real ([arXiv:2601.22832](https://arxiv.org/abs/2601.22832)). The box shows the line of the test that fails, and you decide. Not built yet: `n` offering it as the reject reason, which needs a new part of Ruvi's plugin protocol.

## 6. Security

- **The reviewer** runs in an empty directory and reaches only its model's hosts. Every permission request is denied. Plan mode isn't enough: Zone A mounts the worktree writable in every mode.
- **Its tests** and the broken bodies run in Zone C, each in its own copy with its own build directory, so they can't plant a binary that a proof would use. The harness picks the test's file, never the model.
- **Its text** passes the same checks as explanations ([walkthrough](./walkthrough-design.md)).

## 7. Where findings show

- **Map:** on the box of its function, after what the author agent says and before what the harness checked, with a filter for them (`AI found 2`). A finding outside the changed functions goes on the box of its file, or on the first one.
- **Code:** in the note of its function, above the changed lines (Ruvi decision 0031).
- **The test:** only its line that fails shows, with what it compared.
