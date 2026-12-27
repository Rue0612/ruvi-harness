# The Collective

Teams of agents on one map. Choices and reasons: [decision 0013](./decisions/0013-collective.md). Built so far: PRs 1 to 8, 12 and 14 of section 10.

## 1. Who does what

| Job | Done by |
| :-- | :-- |
| Split the goal, and split it again when the plan fails | **Orchestrator**, a model called only for this |
| Open an agent for each ready piece, and close it | the harness, with no model |
| Know who does what | the map |
| Order the work, settle conflicts | the plan, then the two agents, then a fixed rule |
| Check, join, count tokens | the harness, with no model |

The orchestrator wakes when a piece fails twice, a contract is refused or new work appears. It is a role, not a rank: it can't approve, join or give permissions.

| Size of the goal | Shape |
| :-- | :-- |
| One fix, or steps that depend on each other | one agent |
| Two to about four parallel pieces | one team: plan and map |
| More pieces, across several areas | several teams, each with its own orchestrator on call. They settle contracts with each other, and nobody is above them |

Nobody has compared large projects with and without orchestrators. So they are built last, can be turned off, and are measured both ways (section 9).

## 2. The map

An example on Ruvi. Goal: *"show the language server's hints inside the line, and let plugins add their own"*.

```text
 GOAL  inline hints, also from plugins                    you approve the plan
 |
 |-- TEAM Display          orch.: asleep
 |     agent 1  > D1 draw hints in the line        working
 |     (none)     D2 option and :help              waits for D1
 |     provides [InlayHint v1] ------------+-----------------+
 |                                         | needs           | needs
 |-- TEAM Language server  orch.: asleep   v                 |
 |     agent 2  > L1 ask for hints, cache them     working   |
 |                                                           v
 |-- TEAM Plugins          orch.: asleep
 |     agent 3  > P1 plugins can send hints        working
 |
 |-- BUSY FILES, one at a time:  main.rs  agent 1 now, agent 3 next
 |
 '-- JOIN ORDER  InlayHint v1 > D1 > L1 > P1 > D2        joined test: green
```

One graph: goal, teams, agents, pieces, contracts, functions and proofs, joined by *works on*, *needs*, *provides*, *changed* and *proved by*.

- **The harness holds the only copy.** Copies would drift, and an agent could lie in its own.
- **It is live for all:** who works on what and what changed. Each agent is shown its neighborhood first: its piece, its contracts, and who is on the functions it uses.
- **Seen beats said.** *Seen* by the harness: changes, tests, spending. *Said* by an agent: "I will change this". What was said expires if it does not happen.
- Plans, assignments and agreements go to a small append-only file outside the repository. Everything else is rebuilt.

## 3. From a goal to pieces

1. **A strong model drafts the plan:** pieces, each with a goal, the code it owns, the contracts it provides and needs, and the test that will judge it. Plus one short list of conventions for all. Format: [decision 0030](./decisions/0030-team-plan-format.md), which calls a piece a *task*. An agent proposes it in Plan or Build, by itself or when you ask ([decision 0031](./decisions/0031-asking-for-a-team.md)).
2. **The harness checks it:** no two pieces that may run at once own the same function, no circular waits, a test for every piece. It counts what can run at once, weighed by the size of the pieces, and says which shape of section 1 fits.
3. **If one agent is enough,** the harness draws a card that says so. You choose between one agent and the team. The buttons only call a function, with no model.
4. **You approve the plan.** This is where text written by an agent reaches the others, so a person reads it first. Its length is capped, and invisible characters are shown. A new plan needs the same yes; only moving pieces around does not. With several teams, each orchestrator repairs its own part, and the owner of a contract proposes its new version.
5. **The harness opens a fresh agent for each ready piece,** up to the agent limit. When the piece is done, the agent closes. Its state stays on disk, so it can come back to answer a review. A stuck agent is closed, and another is opened on the same piece. When it counts as stuck: [decision 0032](./decisions/0032-permanent-teams-and-stuck-agents.md).

**Contracts let agents work at the same time.** A contract is the signature of a function or type that crosses two pieces. The harness writes it as an empty stub in both worktrees. A stub has names and types only, with no comments, attributes or text values ([decision 0035](./decisions/0035-contracts-and-their-stubs.md)). Before your review, the work of both is joined and tested as one ([decision 0036](./decisions/0036-tasks-tested-together.md)).

| Role | Does | Cannot | When |
| :-- | :-- | :-- | :-- |
| Orchestrator | drafts and repairs the plan | assign, approve, join | several teams |
| Builder | writes a piece, starting from the project map (`repo_map`): its first message has the outline of the files nearest to its piece, up to 8 KiB, and the tool shows the rest | write the test that judges it | first |
| Tester | writes that test from the contract, before the code; the builder reads it only after you accept it | see the builder's code | later |
| Explorer | reads code, returns paths and lines; a cheap model | edit | only if it beats the map alone |
| Reviewer | looks for problems ([decision 0010](./decisions/0010-reviewer-proves-findings.md)); its word is a hint, never a pass | edit or approve | after the Collective |

**Until the tester exists, the planner writes the judging test.** It comes in the plan, and you approve it with the plan. The builder learns only whether it passes. The test enters your project with the work, in the same review ([decision 0047](./decisions/0047-the-test-that-judged-a-task-is-in-its-review.md)).

## 4. Teams

A team is an area of the code, the agents that work in it now, a budget, and contracts with the other teams. Messages stay inside; other teams see only the contracts.

Teams are permanent areas of a project and cost nothing while idle ([decision 0032](./decisions/0032-permanent-teams-and-stuck-agents.md)). Agents are born for each goal, and a goal links to every team it needs. A specialty lives in the role and the instructions, not in the team's borders.

**A team can span two projects,** such as a plugin and the editor it runs in:

- **The plan** names the project of each piece. What one project promises the other is a contract, like any other.
- **A piece belongs to one project,** and its agent changes nothing in the other meanwhile. Work that touches both is split in two pieces, one for each. The same agent may do one after the other: the only case where an agent takes a second piece.
- **Each project keeps its own accepted line, reviews and merge,** so it is clear what you accept in each.
- **Tests run on both new versions together,** besides each project's own.
- **Merges can't happen at once.** The provider goes first, and each side must also pass with the other's old version. You merge, as always.

## 5. Avoiding conflicts

Cheapest first. Most conflicts should die in the first three.

1. **Cut where the code is loosely tied.** The harness suggests areas from which files use each other and which change together in the history ([decision 0037](./decisions/0037-areas-suggested-from-the-code.md)).
2. **Busy files belong to nobody.** `main.rs` was in 63 of 159 Ruvi PRs. Such files have a queue: one agent at a time, for a short edit. Built so far: two goals that own the same code take turns ([decision 0040](./decisions/0040-goals-take-turns.md)), and two pieces of one plan own the same code when one comes after the other ([decision 0052](./decisions/0052-one-file-after-the-other.md)).
3. **Contracts have an owner, a version and a list of users.** Adding is free. Breaking one makes a new version, and the pieces that use it are marked out of date at once. The team that uses a contract writes its test.
4. **The join order is in the plan:** who provides goes first.
5. **Old readings are flagged.** The harness knows which functions it showed each agent, and at which version. When accepted code changes one, the agent gets the old and new signature. What an agent reads with its own tools is not seen.
6. **All teams are joined in the background,** in the harness's own copy, after each finished piece. Works of two goals that pass alone and fail together are told on their cards, and you decide ([decision 0048](./decisions/0048-works-of-two-goals-that-fail-together.md)).
7. **Only the two agents involved talk** (section 6). If the owner's form of a contract doesn't work for the other team, it answers with a failing test's id.

## 6. Talking directly

**Forms, never prose** ([decision 0043](./decisions/0043-forms-between-agents.md); *settle* is not built yet)**:** free chat lets a planted instruction travel. An agent fills in fields, and the harness writes the sentence the other one reads.

| Form | Fields | Answers |
| :-- | :-- | :-- |
| Settle | function, proposal: *you keep it*, *I go first*, *you go first*, *I adapt to yours*, *I move mine out* | accept, or one counter-proposal |
| Change a contract | contract, new types | accept, refuse with a failing test's id, or counter once; without a yes from all, it stays |
| Ask | contract or function; one of: *ready?*, *who owns it?*, *does this test fail for you?* | from the harness, which knows: yes, no, or a task |
| Hand over | piece, accepted version, ids of proofs and of failing tests | taken, or refused with a failing test's id |
| Help | piece, reason from a list, failing test's id | the harness closes the agent and opens another on the piece |

- **A test crosses as id, pass or fail, and file.** Its code and output are text from another agent. To let the other side read a test, you accept it first.
- **Two rounds, then a fixed rule:** the plan's owner keeps the function; with no owner, whoever changed it first. The other adapts. No form has a deadline or a rank, and no answer never means yes.
- **If the rule can't solve it,** for example when both tests can't pass, it goes to you. A new plan needs your yes.
- **Delivered in time.** A form arrives with the next tool result, and the harness's edit tools don't change a disputed function until its question is answered. An agent's own editor can't be held, so the join is the net.
- **Existing names go straight through. A new name waits for your yes,** since a name can carry an instruction. The plan covers most new names.
- **Crossing over never adds trust.** Text from an agent stays *said by an agent*. Everything that matters is checked by the harness, never taken from a form.

**What reaches you:** plans, new names, every review, a request for more budget, disagreements the rule can't solve, a piece that two agents failed, and anything a safety check stops.

## 7. Spending fewer tokens

| Waste | What stops it |
| :-- | :-- |
| A team where one agent is enough | one agent is the default; the plan check says so |
| Every agent exploring the same code | the project map, built with no model |
| A strong model for everything | a model per role |
| Rereading a changing start of the prompt | short, fixed instructions and tools per role, so the provider's cache works; news goes at the end |
| Rereading a long history | one agent per piece, then it closes |
| Agents checking each other by chat | the harness checks, for no tokens |
| An orchestrator always awake | on call only |
| Work on something out of date | contract versions; pieces stop at once |
| Doomed runs: the same failure three times | the agent is closed, and another is opened on the piece |

Each piece and team has a limit inside the global one, and the map shows the spending. Models predict their own spending badly, so these are limits, not estimates.

Agents share nothing they can write, not even a build cache, which would work as a hidden message board. Only the harness writes shared results. Builds queue under the command limit. The default stays at 4 agents in total; more is your choice in the config.

## 8. Joining the work, and when something goes wrong

In the 377 merge commits of Ruvi and this repository, both sides changed a common file in 100. Git's line merge solves 69, function-level merging adds 6, and 25 needed someone. Sections 3 to 6 exist to avoid those.

- **The accepted line** is your last commit plus what you accepted in reviews. Accepting writes to your files, so they hold it and no second record is kept ([decision 0029](./decisions/0029-proofs-on-your-files.md)). Only accepted code moves from one agent to another. It reaches running agents as soon as you accept it, between their steps ([decision 0041](./decisions/0041-accepted-code-reaches-running-agents.md)).
- **Your unsaved edits never reach an agent.** Changes to `AGENTS.md`, `CLAUDE.md` and other instruction files wait for the agent's next start.
- **A spike** stays on the version it started from, and nothing leaves it until it becomes normal work.
- **Join:** a 3-way `git merge-file` per file, confined and outside any repository. Then a symbol check: each item must have the hash of the one side that changed it, or the file is held. Comments follow Git alone.
- **The same function on both sides** is joined but marked, even on different lines.
- **Held for you:** two new files with one path, deleted against changed, binary, too large. Files that are not Rust get no symbol check.
- **Proof:** format, `clippy`, all tests and Red→Green run on a throwaway copy of your files with this agent's work joined in. If a file is held, nothing is tested. A check that fails runs again without the agent's work, to tell whether it already failed. When the line moves, waiting reviews are joined and tested again: Ruvi updates them in place, with your answers and edits kept, and their old results are marked until the new ones are in. A shared rule that no test covers is not caught.
- **No new crate:** syntax-aware tools can miss conflicts that a line merge reports ([arXiv:2608.11345](https://arxiv.org/abs/2608.11345)).

| Problem | What happens |
| :-- | :-- |
| Stuck, or budget gone | the agent is closed and another starts the piece from the accepted line; the old work waits for your review; after two, a new plan or you |
| Works outside its piece | marked in the review; the owner gets a *settle* form |
| Floods or hoards | extra forms are dropped; one piece each |
| Caught sending a secret (canary, secret scanner), in a request the proxy can read | stopped; what it said leaves the map; agents that got its forms are paused until you look |
| A whole team goes wrong | one key stops it; its pieces and contracts stay |
| A bad plan | the orchestrator can't approve its own plan; you see it first |
| Agents agree on something false | only the harness's proof and your review count |

An approved test can still be weak, and agents on the same model can share a blind spot. Your review stays the last gate.

## 9. What you see, and how we measure

Screenshots come before any interface PR. The map of section 2 is drawn with the review map: a group per team, a node per agent, contracts as lines, red where two are settling. Enter opens the agent's chat, piece or proof. You can edit the plan, move a piece, change a contract or a limit, pause or stop an agent or a team, and write to any of them. Your words are the only free text an agent trusts.

**Benchmark:** the same goals on a real Rust project, several runs each, extending [§8 of the memory design](./memory-design.md).

- **Ways to run:** one agent; agents that don't coordinate; agents that take pieces from a queue; one orchestrator always in charge; the Collective without and with orchestrators.
- **Roles:** one agent; builders with the map; plus the explorer; plus the tester once it exists.
- **Measures:** goals solved by hidden tests, time until accepted, tokens, work thrown away, and how often you were asked.
- **Success,** reported apart, and either one counts: **speed** (at least as many goals, 25% less time, at most twice the tokens) or **quality** (more goals solved, even if slower). The 25% is a first guess, to adjust after the first run.

If orchestrators don't pay for themselves, they stay off.

## 10. Order of the PRs

| # | PR | Test that proves it |
| --: | :-- | :-- |
| | **A. Joined reviews** | |
| 1 | An agent gets only its own work and the accepted line | no unaccepted work crosses from one agent to another |
| 2 | Join in the daemon, with the symbol check | real conflicts, as fixtures |
| 3 | The review uses it, in the daemon and in Ruvi | two agents and an unsaved edit in one file all survive |
| 4 | Accepted line; proofs on the joined tree | harness #55 + #58 replayed shows red |
| 5 | Ruvi: replace an open review; join and test again | accept A, and B is tested again |
| | **B. One team, no orchestrator (first useful version)** | |
| 6 | Plan format with conventions, its checks, and the one-agent card | overlapping or circular plans are refused; invisible characters show |
| 7 | An agent per ready piece, and the map's data; stuck agents are replaced | pieces over the limit wait; a stuck piece gets a new agent; a closed one answers a review |
| 8 | Contracts with owner, version and stubs; pieces tested together | a broken contract fails both; no comment, test code or output crosses |
| 9 | Plan approval and team map (screenshots first) | the whole flow on a small project |
| 10 | Builders start from the project map; a model per role; the explorer as a benchmark variant | measured with and without the explorer |
| 11 | Benchmark, first run | section 9, without orchestrators |
| | **C. Talking directly** | |
| 12 | Accepted work reaches running agents, with a note on what they had read | B read A's old signature and is told the new one; a new `AGENTS.md` waits |
| 13 | *Settle*, with the two rounds and the fixed rule | both change one function, and no person is involved |
| 14 | *Change a contract*, *ask*, *hand over*, *help* | hostile names and text never cross |
| | **D. Several teams** | |
| 15 | Queue for busy files; join order; background joins | two teams need `main.rs`, and neither is lost |
| 16 | Teams with areas and limits; stop a team | one team is stopped, the other finishes; an alarm pauses who got its forms |
| 17 | Roles: tester and reviewer | the builder can't touch its test |
| 18 | Orchestrator on call | a refused contract gives a new plan, and nothing runs before your yes |
| 19 | Benchmark, with and without orchestrators | section 9 |
| | **E. Teams across two projects** | |
| 20 | Plan with a project for each piece; contracts between projects | a piece can't change the other project; a plan without the join order is refused |
| 21 | Both new versions tested together, and each with the other's old one | a change that breaks the old version of the other side is held |

Part A is useful alone, with two agents you start by hand, and PR 1 goes first. Only Rust has symbols and built-in tests today, so teams start with Rust only.
