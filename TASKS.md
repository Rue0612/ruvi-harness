# Ruvi Harness Tasks

Every task follows [`AGENTS.md`](./AGENTS.md) and ships as small PRs.

## v0, done

Daemon, three zones, quotas, worktrees, driver agents, tool permission dialog, `TaskCapsule`, release workflow.

## v1, in progress

**1.C The Collective: teams of agents on one map** ([design](./docs/collective-design.md), [decision 0013](./docs/decisions/0013-collective.md)). After the open chat work and fixes, and before what is left of 1.1 to 1.4.
- [x] A. Joined reviews: join with your text and accepted work, prove the joined tree, test again when it moves
- [ ] B. One team: a plan with owned pieces, contracts and tests that you approve; an agent for each ready piece; a shared map. Built and reachable, but off by default (`teams`) until a whole team is tried with a real model
- [ ] Benchmark: one agent, uncoordinated agents, a queue and one orchestrator in charge; each role
- [ ] C. Direct talk in fixed forms; accepted work reaches running agents. Done: both. Missing: the *settle* form for two agents that disagree. In a small comparison (eight conflicts) the fixed rule was enough: the owner of the function in the plan goes first. So it needs no judge
- [ ] D. Several teams: queue for busy files, background joins, limits, roles, an orchestrator on call for each. Benchmark with and without it. Done: goals take turns on the same code, a warning when two goals fail together, a token limit per goal, teams for areas of the code, stopping a goal. The orchestrator is the project's chat: it plans teams and proposes a fix for a stuck task. Missing: the tester role (drawn, not approved), the reviewer role and the benchmark
- [ ] E. Teams across two projects, one half in each and the provider first ([decision 0153](./docs/decisions/0153-a-team-of-two-projects.md)). Done: a team keeps its other project, which you choose on the screen of the teams and join in the other Ruvi. So far that only joins the two teams: each goal stays in one project. Missing:
  - [ ] A goal with a part in each project (step 3). The project that provides goes first, and the other one's Ruvi asks to start its half once you accepted the first. Only a sentence with the goal and the signatures cross, with a limit of size, hidden characters shown and no comments, and you read them before they leave and before they are used. It loosens what crosses between projects, so it is off by default, and its screens are drawn for approval first
  - [ ] The team on the map, in a folder of its own with a line to its two projects (step 4). The line needs a new public field in Ruvi
  - [ ] Both new versions tested together. Needs a decision of its own
- [ ] After the Collective: send a message to an agent in the middle of its turn. Until then it waits for the turn to finish ([decision 0027](./docs/decisions/0027-messages-wait-for-the-turn.md))

**Approved since, now**
- [x] A chat's next accepted review goes on the same pull request (Ruvi `T8.1`)
- [x] "Just make the pull request": a tool for the agent, and the secret check on what would be pushed (Ruvi `T8.3`, [decision 0155](./docs/decisions/0155-a-pull-request-before-the-review.md))
- [x] The chat shows the number and address of the pull request (Ruvi `T8.2`)
- [ ] When you accept only a part of a function, the pull request explains only that part. To choose: it needs a new optional field in Ruvi's plugin protocol ([decision 0147](./docs/decisions/0147-a-chat-goes-on-the-same-pull-request.md), limits)
- [x] Each new chat is told your own rules and the project's `AGENTS.md` ([decision 0090](./docs/decisions/0090-every-conversation-starts-with-the-rules.md))
- [x] Your own rules in a separate file, named in `config.toml` (Ruvi `T8.7`)
- [x] Agents answer how to use Ruvi ([decision 0078](./docs/decisions/0078-an-agent-asks-ruvis-help.md))
- [x] The daily limit counts tokens read again from the cache apart ([decision 0094](./docs/decisions/0094-cached-tokens-count-only-in-the-cost.md))
- [ ] The Antigravity driver, brought forward from 3.2. Its pull request 10 has the install and the sign-in, tried only against a stand-in of Google. The real `agy` was never tried
- [ ] Sign in with a pasted code, when the browser's answer can't reach this computer. Then `paste_code = true` in each driver that takes a code. Started in #353
- [x] A page for every screen and each choice on it (Ruvi `T8.5`), in [`docs/screens/`](./docs/screens/README.md)

- [ ] One chat per project: you talk in one place, it starts the agents and brings back their answers. Each new agent shows as one thin line under the reply. Approved. It includes the orchestrator of 1.C part D
  1. A capsule of each chat, written after every turn (1.4). Done
  2. The project chat that answers and renews its conversation. Done
  3. Agents opened from it, one line each ([decision 0117](./docs/decisions/0117-the-projects-chat-opens-agents.md)). Done
  4. Their questions in the chat ([decision 0118](./docs/decisions/0118-an-opened-agent-waits-for-your-yes.md)). Done
  5. Team plans, and the orchestrator that wakes when one of its tasks gets stuck ([decision 0139](./docs/decisions/0139-the-projects-chat-plans-teams.md)). Done
  6. Notes, and their titles at the start of each conversation ([decision 0157](./docs/decisions/0157-notes-in-the-projects-chat.md)). Done
  7. Measuring
- [x] One screen with everything that waits for you in a project or a team: you mark each answer and send the marked ones together. Approved
  1. The agent's reason comes with its call ([decision 0131](./docs/decisions/0131-the-reason-of-a-call.md)). Done
  2. The screen, with the calls that wait ([decision 0137](./docs/decisions/0137-one-window-for-everything-that-waits.md)). Done
  3. Requests for access, with the command you write. Done
  4. Questions of a chat that you opened. Done
- [ ] Agents read the same code again less often, with a free measurement of where the tokens go that can be run again

- [x] Plan mode shows the agent the editing tools and refuses each use, instead of leaving them out. Rule 10 of `AGENTS.md` says so ([decision 0104](./docs/decisions/0104-plan-mode-has-the-same-tools.md))

**1.0 Agent chat tab:** done.

**1.1 Code maps** ([cartography](./docs/cartography-design.md), [walkthrough](./docs/walkthrough-design.md))
- [x] Rust index, graph, blast radius and architecture diff
- [x] Diagnostics from Ruvi's LSP
- [x] Walkthrough of each review
- [x] Explanations and their cache, in the daemon
- [x] A call by a name that the standard library has too is not a sure link ([decision 0108](./docs/decisions/0108-a-common-name-proves-no-link.md))
- [x] Links follow a module's `use`, and a path through a type uses the type ([decision 0109](./docs/decisions/0109-links-through-use-and-types.md))
- [x] The review map tells an unsure link from a sure one ([decision 0150](./docs/decisions/0150-only-a-sure-link-is-drawn-in-a-review.md))
- [x] Whose method a call is, from the types written in the code ([decision 0149](./docs/decisions/0149-the-types-written-say-whose-method-a-call-is.md))
- [x] The code map, in this order. First, agents can ask it who uses something and what may break (`find_uses`)
- [x] Then your own map: the parts of a program, by module and from above, with what changed since your last look ([decision 0115](./docs/decisions/0115-the-code-map-opens-on-what-changed.md))
- [ ] Code map: the level of the programs. Whether it is worth it is decided after some use of the parts
- [ ] Follow an action step by step, for you and for agents
- [ ] The map of all projects, and the messages between programs
- [ ] Ask for explanations from the map. The agent already explains every node when a review opens ([decision 0068](./docs/decisions/0068-the-agent-explains-its-review.md)). Missing: asking for one; the service answers, but nothing asks it

**1.2 Tools and checks**
- [x] `verify` tool, with the line and column of a syntax error ([design](./docs/verification-design.md))
- [x] `git` and `cargo` shims, with compact output ([design](./docs/command-shims-design.md))
- [x] `shell` tool: any command, in Zone C, after you allow it ([decision 0015](./docs/decisions/0015-shell-tool.md)), taken out again ([0089](./docs/decisions/0089-no-shell-tool.md))
- [x] Agents ask for access, and you name each command they may run ([design](./docs/access-design.md))
- [x] Wasted calls in the flight recorder ([design](./docs/flight-recorder-design.md))
- [x] Surgical reads and edits for agents ([design](./docs/surgical-tools-design.md))
- [x] `repo_map` for agents, of the code as it is now ([design](./docs/surgical-tools-design.md))
- [x] `find_uses` for agents: who uses a symbol, asked before changing it ([design](./docs/surgical-tools-design.md))
- [x] `list_files`, `search_text` and `create_file` for agents without a terminal ([design](./docs/surgical-tools-design.md))
- [x] Red→Green proofs and gate badges in the review ([design](./docs/test-proofs-design.md))
- [x] Review signals without a model: untested functions, new use of processes, network and files ([design](./docs/reviewer-design.md))
- [x] Mutation testing on demand, from the review map ([design](./docs/reviewer-design.md))
- [ ] LSP quickfix step in `verify`, once Ruvi's API can apply code actions

**1.3 Memory** ([design](./docs/memory-design.md)). Needs the MCP socket from 1.4. Always on; being built.
- [x] Notes, event log and single writer, on by default ([decision 0103](./docs/decisions/0103-memory-is-on-by-default.md))
- [x] The daemon opens each project's memory, with a switch for each project
- [x] The daemon notes by itself which test failed with which change, with surprise, promotion and decay
- [x] Agents get the titles that fit their task and `memory_search`; a note that is used lasts longer
- [x] Agents propose notes with `memory_propose`; you read, change and keep them as text
- [x] A screen of all notes, to read, change and delete them
- [ ] Surprise of a test outside the blast radius of an edit, once the code graph resolves more links
- [x] A note with a command that worked, or a name that doesn't match the code, can pass to other tasks, each only after your yes. No note when the code map already answers
- [x] Quarantine and purge ([decision 0154](./docs/decisions/0154-notes-of-a-stopped-agent.md))
- [x] Stable first-prompt block
- [ ] Export notes, and read committed ones as `repo`
- [x] `:HarnessStats`: what the agents used and wasted
- [ ] Benchmark gates (§8 of the design)

**1.4 MCP**
- [x] One MCP socket for each agent
- [ ] Capsules, code graph, explanations and test results for outside tools
- [x] Write each chat's capsule after every turn
- [x] One chat for each project that answers questions, with short conversations for the AI ([decision 0110](./docs/decisions/0110-one-chat-for-each-project.md))
- [x] The project's chat opens agents, shows a line for each, and answers their questions
- [ ] Offer agents `collective_read_capsule` again, for their own chat only. Until then no agent gets it
- [ ] README and demo GIF for v1

## v2: agents working together

- [x] 2.3 Many tasks on one screen, as part of the team map (with `teams` on)
- [x] "Test the tests" is the `t` key of the whole review map instead of a node, and each function shows its result
- [ ] 2.4 AI reviewer on demand, after the Collective ([design](./docs/reviewer-design.md)). On the review map it is the `f` key, "Find problems with another AI", and runs only when asked
- [ ] README and demo GIF for v2

## v3: remote, routing and proofs

- [ ] 3.1 Opt-in remote access (Tailscale, SSH or mTLS, no TCP port by default) and a queue that survives restarts
- [ ] 3.2 Choosing a model by task, local models, more drivers (Antigravity moved to v1), and an optional native mode
- [x] 3.3 CI attack suite (`attacks_zone.rs` in `ruvi-harnessd`): null byte in a host, symlink escape, CVE-2026-25725, UDP and DNS from Zone C, canary, quotas across projects
- [ ] 3.3 CI token benchmarks, and a decision on moving `collective` to its own repository
- [ ] README and demo GIF for v3

## Later

No version yet.

- [ ] Time-Travel: go back to earlier states of an agent's work
- [ ] A/B Duel: two models on the same task
- [ ] `:harnessteach`: skip what you already know
- [ ] Tool plugins, like the agent ones: engines, tools and others, for example to test in a browser or take screenshots of what an agent is testing in its sandbox. Needs its own proposal first. The proposal starts with letting agents test terminal programs. Plugins speak MCP, and the terminal tool comes first, in five pull requests: two in Ruvi, two here and one in a new repository. Approved to start on 2026-12-29; the two in Ruvi are merged. The harness can already take tools you add ([decision 0114](./docs/decisions/0114-tools-you-add-speak-mcp.md)); the terminal tool is written, in its own repository, `ruvi-terminal`. Missing: a picture that looks like your own terminal, then short recordings, and its first release. Watching the agent opens a new terminal window. A live picture-in-picture inside Ruvi is for the graphical version only
- [x] Open Ruvis tell each other their teams and goals, and the project's tab has every open project as a folder ([decision 0144](./docs/decisions/0144-open-projects-are-folders-of-one-map.md))
- [ ] Test a program together with the agent, smallest version, after the terminal tool: the agent takes it up to the point you ask, in a shared terminal; you use it; you give it back with a note
- [ ] History mode of the team map: finished goals, search in them, ask the AI about them, and let the AI build a map from old ones. How long they are kept is decided then
- [ ] The map of the plan, next to the architecture map. The plan lives in the harness: drawn by code from the plan, with no AI, so it costs no tokens and updates by itself. The first screens are done (`:Harness project`, [screen](./docs/screens/project.md)): the teams, a board and a timeline of the same work, with what each agent is doing. A `NEW` card can be kept as a task. The board is approved: a columns layout of Ruvi's map (Ruvi `T8.20`, done). A task can carry an optional source and its id in an outside service. The plan is already saved for each project and can take the tasks of `TASKS.md`. The service lists the project's decisions, and a task can have the number of one ([decision 0129](./docs/decisions/0129-decisions-beside-the-plan.md)), which the timeline shows in a folder
- [ ] One connection plugin for each outside service, Jira first: it brings its tasks to the board and, if you allow it, sends the state back
- [ ] A warning for text that is not real English, as one more layer against prompt injection. No design yet
- [x] Read a whole note in its own window, with its full title
- [x] Smaller release files: `lto = "fat"`, and `opt-level = "z"` for the small programs
- [ ] A local copy of the few ACP messages in place of their crate, which brings many others. Measure again first. Started in #166
- [ ] Clean the harness's own Git repository of a project ([decision 0084](./docs/decisions/0084-a-repository-of-the-harness.md)), which only grows today
- [ ] Two agents that changed the same line, and a change of only a file's permissions, without copying by hand
- [ ] Reviews follow the path of the code: what starts it, what it calls, where it ends, then tests and help. Comes after Ruvi's `T8.25`
- [ ] A researcher agent that reads the web for the others, and a session without internet that stays open between commands, for tests that need a server
- [ ] A cache for builds and tests, much later. An agent must not be able to change what a review reads from it
