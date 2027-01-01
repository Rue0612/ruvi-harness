<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/brand/svg/ruvi-harness-wordmark-dark.svg">
    <img alt="ruvi-harness" src="./docs/brand/svg/ruvi-harness-wordmark-light.svg" height="119">
  </picture>
</h1>

[![CI](https://img.shields.io/github/actions/workflow/status/Rue0612/ruvi-harness/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/Rue0612/ruvi-harness/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square)](./Cargo.toml)
[![GitHub Stars](https://img.shields.io/github/stars/Rue0612/ruvi-harness?style=flat-square&logo=github&label=Stars)](https://github.com/Rue0612/ruvi-harness/stargazers)
[![GitHub Sponsors](https://img.shields.io/github/sponsors/Rue0612?style=flat-square&logo=githubsponsors&logoColor=white&color=ea4aaa&label=Sponsor)](https://github.com/sponsors/Rue0612)

AI agents for [Ruvi](https://github.com/Rue0612/ruvi), blazingly secure and blazingly fast, with support for swarms and proper cartography of your projects. Each AI works in its own sandbox and Git worktree.

> **Early stage:** expect rough edges. This page describes `main`, which needs Ruvi 0.6.0 or newer. What each version brings is in its [release](https://github.com/Rue0612/ruvi-harness/releases).

![Demo GIF: the daemon starts, an agent gets its own worktree, a write outside it is blocked, and the task is read back through collective](./docs/demo.gif)

## Why ruvi-harness?

**See what changed, not only the diff**

- **Every change comes with a map.** After each chat turn, the review opens with what changed, what depends on it, what is risky and what can run on your machine once accepted.
- **Tests that prove something.** In Rust projects, the map shows which new tests fail on the old code and pass on the new one. The daemon runs them, so an agent can't make it up.
- **0 tokens.** The map is made on your machine, with no model. It understands Rust today; any other file is one box.
- **Fast.** It maps Ruvi's own 124,000 lines in about 0.6 s, and one changed file in under 10 ms ([numbers](./docs/cartography-design.md#6-performance)).

**Safe even if the agent isn't**

- **Real sandboxing.** Agents and the harness itself run under bubblewrap and Landlock. If the system can't enforce it, nothing runs.
- **Your files stay yours.** Each agent works on its own branch, outside your project. Nothing changes until you accept it in Ruvi.
- **Your API keys stay out.** A proxy adds them outside the sandbox, and only reaches the hosts you allow.
- **You're asked first.** When an agent asks to run a tool, Ruvi asks you. No answer means no.
- **No free terminal.** Agents run only `cargo check`, `test`, `clippy` and `fmt --check`, and read-only `git`, in a second sandbox with no network. They can't run any other command line, and a repository's Git hooks never run.
- **Built against real attacks.** We studied what went wrong in other agent tools, and [how to stop it here](./ARCHITECTURE.md#7-threats-seen-in-other-tools).

**Run a swarm, keep the bill small**

- **Many agents at once,** in one project or several.
- **Pick up where you left off.** Chats are saved, and an old one goes on with the agent's memory.
- **Spending has a limit,** for each agent and for all of them together.
- **Less noise in the context.** Agents can read and edit one function instead of a whole file. They get short `cargo` and `git` output, and one `verify` tool that checks syntax, format and build.
- **Bring your agent.** Claude Code with your own login or API key, or any agent with a driver.
- **No telemetry, no npm, no `unsafe` in our code.**

## What's next

- **Collectives:** agents on the same project share notes, test results and the code map.
- **Swarms that merge:** changes to different functions join by themselves, and you're warned when two agents touch the same one.

The full plan is in [`TASKS.md`](./TASKS.md).

## Install

You need Linux 5.13+ with Landlock, bubblewrap 0.12 or newer, and a Git with the fix for [CVE-2026-111760](./docs/cartography-git-access.md): 2.56.1, or the latest patch of 2.50 to 2.55. Add this to `~/.config/ruvi/config.toml`:

```toml
[plugin.ruvi-harness]
url     = "https://github.com/Rue0612/ruvi-harness"
version = "0.4"
allow   = ["ui", "review", "editor-read", "project-read", "listen-local", "open-links", "help-read"]

[plugin.ruvi-harness.service] # the daemon, which runs the agents
allow = ["project-read", "exec", "listen-local"]

[plugin.ruvi-harness.config.agents.claude]
kind    = "driver"
url     = "https://github.com/Rue0612/ruvi-harness-claude-driver"
version = "0.1"
sites   = ["api.anthropic.com", "platform.claude.com"] # the second is for the sign-in
```

Then open `ruvi` in a project and type `:harness`. Ruvi downloads the rest in the background: the plugin, its daemon, the driver, and Claude Code, once Anthropic's signature on it checks out. Press `<Esc>` and `s` to sign in.

- **The daemon** (`ruvi-harnessd`) runs in a sandbox that Ruvi makes, one for each project. It reads that project and never writes in it. Of the rest of your files it sees only the programs you can run, and it reaches only the `sites` above. Each agent runs in a smaller sandbox inside those limits. Without the `service` section nothing starts, and Ruvi shows the lines to add.
- **Closing:** when every Ruvi of the project has closed, the daemon lets the agents finish and ends ([decision 0074](./docs/decisions/0074-one-daemon-that-ends-cleanly.md)).
- **Updates:** `ruvi --update-plugin ruvi-harness`, or `u` in `:packages`. Agents at work finish first, then the new version takes over and the chats go on.
- **Removing:** delete the lines above from `config.toml`, or Ruvi installs it again when it opens. Then `ruvi --remove-plugin ruvi-harness` ends the daemon and deletes the programs. Chats, worktrees and the agents' login stay in `~/.local/share/ruvi/plugin-data/ruvi-harness`.
- **On Windows,** use it in WSL. WSL stops when its last terminal closes, and the agents at work with it, unless you turn off its [idle timeouts](https://github.com/microsoft/WSL/issues/13291).

On macOS, agents don't start yet, because there's no sandbox for them. The plugin itself needs `allow_unsandboxed = true` there (`:help allow_unsandboxed`).

Agents don't work in Git LFS projects yet, or where the project's own `.git/config` names a program, like `core.sshCommand` or `gpg.program`. Move those settings to `~/.gitconfig` ([why](./docs/decisions/0012-git-config-that-names-programs.md)).

Releases have binaries for `x86_64-linux` and `aarch64-linux`, with `SHA256SUMS`. Only Linux is checked and released for now. To build it yourself, use Rust 1.90+: pin a commit with `rev` instead of `version`, and run `cargo build --workspace --release --locked` in `~/.local/share/ruvi/plugins/ruvi-harness/source`.

## Commands

| Command | What it does |
|---|---|
| `:harness` | The project's chat, where you ask about all of it. The first time, the start screen takes your message |
| `:harnessnew` | Start screen: write what you want, and a new agent starts on it |
| `:harness project` | The project in three views, with `Tab` between them: its teams and agents, a board, and a timeline of its tasks. `c` on the project's card copies the tasks of your `TASKS.md` to its plan, after your yes |
| `:harness code-map` | Map of the project's code: its parts in folders, who uses whom, and a dot on what changed since you last looked. Only Rust, and only what is committed |
| `:harness teams` | All the project's teams: the harness suggests them from the code, and you change and confirm them |
| `:harnessworktrees` | Worktrees in a window. `<CR>` opens one in a tab |
| `:harness start {agent}` | Start an agent in a new worktree |
| `:harness chat` | List this project's chats. `<CR>` opens one, also after its agent ended |
| `:harness prompt {id} {text}` | Send one message and show the answer |
| `:harness cancel {id}` | Stop the current turn |
| `:harness stop {id}` | End the agent and its commands, even in the middle of a turn. Its worktree and chat stay |
| `:harness running` | List running agents |
| `:harness usage` | What the agents used today, of the limits |
| `:harness sign-in {agent}` | Who the agents are signed in as, to sign in or out. The name can be left out |
| `:harness notifications` | Choose what Ruvi tells you when it happens, with `teams` on |
| `:harness restart` | End the daemon now and start it again, after your yes |
| `:harness new {name}` | New worktree on `ruvi/agent/{name}-{n}`, from `HEAD`. That branch is in the harness's own repository, not in your project ([decision 0084](./docs/decisions/0084-a-repository-of-the-harness.md)). Names use `a-z`, `0-9` and `-`, up to 32 characters |
| `:harness list` | List worktrees in a message |
| `:harness open {id}` | Open the worktree in a tab |
| `:harness checkpoint {id} [message]` | Commit everything in the worktree |
| `:harness remove {id}` | Remove the worktree and branch, unless work would be lost |
| `:harness discard {id}` | Remove them anyway. Neither command works while the agent runs or has a task of a goal that is not over ([decision 0069](./docs/decisions/0069-a-worktree-in-use-is-locked.md)) |

`<Tab>` completes subcommands, ids and agent names.

- **Project chat:** `:Harness` goes to the one chat where you ask about the whole project: the code, how to do something, or how the agents are doing. It only reads: it can't edit, run commands, or approve, accept or merge anything, and it takes no place of an agent. Ask for work and it opens an agent for each separate thing, up to five for a message. Each gets your message word for word and is one line under the answer: `<CR>` opens its chat, or its review once it is ready, and `m` shows it on the map ([decision 0117](./docs/decisions/0117-the-projects-chat-opens-agents.md)). What it asks waits there for your answer with no time limit, and then it goes on by itself ([decision 0118](./docs/decisions/0118-an-opened-agent-waits-for-your-yes.md)). With `teams` on it can also propose a plan for a team, which starts only after your yes. When the agents of that plan give up on a task, its AI runs once and can propose another text for it, which waits for your yes too ([decision 0139](./docs/decisions/0139-the-projects-chat-plans-teams.md)). For you it is one conversation. Its AI starts a new one after a pause of an hour or when it is long, with your last messages and the titles of the [notes](#configuration) you kept, so an old talk doesn't cost tokens again. What it finds out it can write down as notes, which wait for your yes in one line at the end of the chat ([decision 0157](./docs/decisions/0157-notes-in-the-projects-chat.md)). `<C-a>` chooses its AI. Each message goes by itself after `saved_chats_days` ([decision 0110](./docs/decisions/0110-one-chat-for-each-project.md)).
- **Start screen:** `<leader>hn` (`:HarnessNew`) opens it for a separate agent, and `home = "ruvi-harness"` in your `config.toml` makes it Ruvi's first screen. `<CR>` starts the agent, `<Tab>` switches Build and Plan, `<C-a>` the agent. `<Esc>` shows the menu and `i` goes back to the text.
- **Sign-ins:** `s` in the menu shows who the agents are signed in as and where that login is kept, and signs in or out. The agents have a login of their own, apart from the one you already use. Ruvi asks before it opens the sign-in page, with the `open-links` permission, and only the provider's own program sees the login ([decision 0058](./docs/decisions/0058-a-login-only-for-the-agents.md)). When a login ends, the chat asks you to sign in again, and your message goes out by itself after that ([decision 0060](./docs/decisions/0060-an-ended-sign-in-asks-in-the-chat.md)). The window gives the line to add to `config.toml` when a site is missing there. Needs a driver with a `[driver.sign_in]` table and a Ruvi with decision 0056.
- **When the plan of your AI runs out:** its agents stop where they are and keep their memory and files. One question, in the chat and in the pending list, counts for all of them: wait and go on when the plan renews, go on with paid extra usage if your account has it, choose another AI, or stop. Nothing is paid without your yes, except that some providers say that they charge only after the first paid request ([decision 0075](./docs/decisions/0075-a-plan-that-ran-out-asks-once.md)). Needs a driver that reports it; the one for Claude Code does since 0.1.5.
- **Spending limits:** `l` in the menu shows what was spent and changes the limit of all agents together and of each new agent. `<C-l>` in a chat, or `L` on a card of the map, also changes the limit of that agent. A change counts at once ([decision 0057](./docs/decisions/0057-spending-limits-are-changed-in-the-harness.md)).
- **What the agents used:** `:HarnessStats` shows the tokens of this project's chats: new input, input from the cache and output, the calls that were wasted, and about how much the harness itself added. Above them is what is left of your plan, with a bar for each limit and when it renews ([decision 0158](./docs/decisions/0158-what-is-left-of-a-plan-is-asked-apart.md)). That needs a driver that tells it. Only sizes and counts are recorded, on your computer, and they go with the chat.
- **AI models:** `a` in the menu chooses one agent and model for everything, and another for chats, the orchestrator or the agents of a team. `<C-a>` in a chat changes that chat: another model of the same agent keeps its memory, and another agent reads the chat again, which costs tokens ([decision 0042](./docs/decisions/0042-choosing-the-ai-model.md)). The orchestrator answers in the project's chat. An agent that never ran is started to list its models, with no network and without your login. On the map, `a` on a card with an agent and `m` change that agent's model; an agent of a team stays the same agent.
- **Saved chats:** `<leader>hc`, `<C-o>` on the start screen or `c` in its menu lists this project's chats. `<CR>` opens one, even if its agent ended or its worktree is gone; the agent starts again with your next message. `d` deletes it for good after a question that starts on Cancel, and stops its agent first if it runs. A chat not used for 30 days goes by itself ([decision 0024](./docs/decisions/0024-saved-chats.md)).
- **Project:** `<leader>hm`, or `m` in the menu. The project is an open folder with its teams, agents and tasks; `<CR>` on a team opens it, with a line for each goal over its agents. `Tab` shows the same work as a board and as a timeline. A card says what its agent was asked, what it does now and whether it needs you. `NEW` is work that is not in the plan. `hjkl` move, `<CR>` opens the chat, `n` starts an agent, `m` goes back to the last chat (and `m` in a chat comes to its card), `q` goes back. Needs a Ruvi with decision 0140.
- **Code map:** `<leader>hC`. The parts of a program, in folders. `<CR>` goes into a folder and then a part: who uses it is over it, what it uses is under it, and what it is for and what changed are beside it. `-` goes out, and `<Tab>` shows every part from above. `n` goes to the next part that changed, and `a` lists the other programs. The first folders come from the code. `o` puts the parts in others: by what works together, with no agent, or by what each part does or as you say, with an agent that only reads and costs tokens. Nothing is kept until `y`, `u` goes back, and no file moves ([decision 0115](./docs/decisions/0115-the-code-map-opens-on-what-changed.md)). Needs a Ruvi with decision 0121.
- **Notifications:** `o` in the menu, with `teams` on, chooses what Ruvi tells you when it happens: an agent needs you, a plan waits, a goal is done, or a test keeps failing. `<Space>` changes a line. What needs you stays in the pending list in any case ([decision 0097](./docs/decisions/0097-you-choose-what-you-are-told-of.md)).
- **A stuck task:** when the agents of a task gave up, its card asks what to do: read what the last one did, change the task in the plan, try with a new agent, or leave the task out. `e` on the card opens the text of the plan on that task. Only that task can change, and each `:w` sends it without starting an agent. Leaving it out also takes the tasks that need it, after a second question with their names ([decision 0098](./docs/decisions/0098-what-you-decide-about-a-stuck-task.md)).
- **One agent of a team:** `a` on its card can pause it (`p`, and again to go on), stop it (`x`) or give its task to a new agent (`t`). The other agents go on. `w` writes to every agent of the goal: they read it before their next turn, and agents that open later read it with their task ([decision 0099](./docs/decisions/0099-what-you-do-with-one-agent-of-a-team.md)).
- **Teams:** a team is a name and the folders and files it looks after. `:harness teams` shows those the code suggests, with no model. `r` renames, `J` joins, `p` adds a folder or file, `n` makes a team, `x` removes one and `u` undoes. `w` chooses another open project that the team works on too: the Ruvi there lists the team with what waits, and asks if it is a new team or one of its own. So far that only joins the two teams ([decision 0153](./docs/decisions/0153-a-team-of-two-projects.md)). `<CR>` opens a team: mark paths with `<Space>`, then `s` makes a new team with them, `m` sends them to another and `x` takes them out. Once confirmed, each card says how many goals it has. A task that waits because another goal works on the same code says `Waits for:` and that goal. When works of two goals pass alone and fail together, both cards say `Fails with:` and the other goal ([decision 0048](./docs/decisions/0048-works-of-two-goals-that-fail-together.md)). The map of teams shows only teams with a goal; `t` on the project's folder opens this screen, and closing it goes back (`q`, or `-` with a Ruvi that has `back`). Nothing counts until `y` and your yes, and the list stays on your computer ([decision 0044](./docs/decisions/0044-the-screen-that-confirms-teams.md)). Needs a Ruvi whose map cards can ask for text and be a folder.
- **Build and Plan:** in Plan the agent only reads. `<Tab>` switches them in a chat too, for your next message.
- **Tools:** when an agent asks to run one, Ruvi asks you: Deny or Allow once. No answer means no. The question shows the whole call; one too long for it is refused. There is no tool that runs any command line ([decision 0089](./docs/decisions/0089-no-shell-tool.md)).
- **Commands you allow:** an agent that needs another command says why, and you write it. Allow it once or always in the project. It runs exactly as you wrote it, with no network, and changes only the agent's worktree ([decision 0102](./docs/decisions/0102-an-agent-asks-for-a-command.md)). `r` in the menu lists the project's commands, to add and remove. When a file of one changed, it stops and you see the change first ([decision 0112](./docs/decisions/0112-you-see-and-remove-what-you-allowed.md)). Needs a Ruvi whose windows have a text field.
- **Chat:** each one is a tab, and closing it stops the current turn. `<CR>` on a review opens it, and on a tool's line the file it names. Open reviews, questions, reject reasons not sent yet and failed turns wait in the pending list (`<leader>hp`). A review you did not finish before closing Ruvi opens again with its chat, and until then the chat says `to review` in the list of chats and counts in the pending list ([decision 0125](./docs/decisions/0125-reviews-wait-after-ruvi-closes.md)). When the AI no longer has a conversation, the chat asks before it sends the messages again to a new one ([decision 0138](./docs/decisions/0138-a-lost-conversation-asks-to-go-on.md)).
- **Writing while it works:** a message sent during a turn waits in the chat and goes when the turn finishes. If the turn is cancelled or fails, or its agent is stopped, it isn't sent: the chat says so and the text goes back to the box.
- **Marked messages:** press `v` on messages in the chat, then `i` to reply to them. The agent is told which ones they are, and reads their text with its `chat_read` tool. It can't read the rest of the chat.
- **Questions about Ruvi:** ask any agent how to do something in Ruvi. Its `ruvi_help` tool answers from the `:help` of the version you have, with the keys you set and the commands of your plugins. It needs the `help-read` permission, which gives nothing else: without it the agent says how to allow it. What the tool answers goes to the agent's AI provider, but never text you wrote in `config.toml` ([decision 0078](./docs/decisions/0078-an-agent-asks-ruvis-help.md)). Needs Ruvi 0.3.0 or later.
- **Reject reasons:** what you write when you reject a change goes to the agent with your next message.
- **Review:** each chat turn ends in a Ruvi review with a map of the change. The agent that did the work says there what each change does and why, before what the harness checked, and tells it in steps: when something happens, then what follows. `s` shows the map in groups instead ([decision 0156](./docs/decisions/0156-the-agent-tells-its-review-as-steps.md)). The steps need a Ruvi newer than 0.6.0, and the chat shows how much that cost (`explain_reviews = false` turns it off). A file you also changed is joined with your text first, even if it isn't saved, and functions both sides changed are marked. A file the agent deleted has a card too, and goes to the trash only if you accept and finish ([decision 0076](./docs/decisions/0076-a-review-holds-deleted-files.md)). Conflicts, and binary or large files, are listed, for you to copy from the worktree.
- **Just the pull request:** ask for it in the message ("fix it and make the pull request"). Once the harness tested the work and found no known secret in it, Ruvi asks you one question, and your yes sends code that you read on GitHub, before you merge. It is off until Ruvi's `config.toml` has `direct_pull_requests = ["ruvi-harness"]`. GitHub's checks run that code before you read it, and in a public repository everybody can see it. When something speaks against it, you get the normal review, and the chat says why ([decision 0155](./docs/decisions/0155-a-pull-request-before-the-review.md)). Needs a Ruvi newer than 0.6.0.
- **Test the tests:** press `t` on that map, or right-click it. The harness breaks each changed function on purpose, and its box says whether a test noticed ([design](./docs/reviewer-design.md)).
- **Find problems:** press `f` on that map, or right-click it, and pick the AI that reads the change. It gets the changed code and your request, no tools and no file, and only its own sites. What it finds shows on each function's box, and the harness runs the test the AI wrote for it, on the code before and after the change, in a sandbox: the box says "a test fails now", or "not proven". It accepts and rejects nothing ([design](./docs/reviewer-design.md#4-the-model)).
- **History:** an agent's `git log` starts at the version it started from ([why](./docs/decisions/0018-git-directory-per-agent.md)).
- **Ignored files:** `.worktreeinclude` lists the ones to copy into new worktrees, like a `.gitignore`. The agent can read them, so leave secrets out. They never get into its commits or a review, whatever it does to its ignore rules, and the project's chat gets them again before each answer ([decision 0148](./docs/decisions/0148-copied-files-stay-out-of-reviews.md)). The exceptions are `.env` and `.envrc`: in the `.env` at the top the agent sees only the names, with fake values and no comments, and the others (`.env.local`, or a `.env` in a folder) and every `.envrc` look empty ([decision 0066](./docs/decisions/0066-an-agent-sees-nothing-of-envrc.md)). Only those that end in `.example`, `.sample` or `.template` show as they are. The Git history the agent sees has no text of these files either ([decision 0067](./docs/decisions/0067-git-shows-no-env-text.md)). Tests the agent runs get the fake values too, even for a port, and may fail because of it. With an API key (`inject`), the agent is also stopped if it sends the model a value of the `.env` or `.envrc` at the top whose name says it is sensitive, or one that looks like a credential, such as an address with a password or long random text ([decision 0064](./docs/decisions/0064-an-agent-sees-no-env-value.md)). With a subscription those requests can't be checked: see [Secrets](#secrets).

## Configuration

Everything is in `[plugin.ruvi-harness.config]`. The daemon reads your config file directly and never a repository's. A wrong key stops it from starting.

| Key | Default | Meaning |
|---|---|---|
| `checkpoint_name` | `"Ruvi harness"` | Author of checkpoints |
| `checkpoint_email` | `"ruvi-harness@localhost"` | Email of checkpoints |
| `checkpoint_message` | `"Checkpoint"` | Default message |
| `write_policy` | `"review"` | After a turn: `"review"`. `"auto_apply"` and `"direct"` are reserved and rejected at startup until wired ([decision 0001](./docs/decisions/0001-opt-in-write-policy.md)) |
| `on_quota_exhausted` | `"ask"` | When the plan of an AI runs out: `"ask"`. `"wait"` and `"fallback"` are reserved and rejected at startup until wired |
| `fallback_agents` | `[]` | Agent ids to try, in order, with `"fallback"` |
| `max_global_agents` | `4` | Agents at once, in all projects. One project runs at most 36, or fewer when you raise the two limits below, so that there is always room for the agents' commands ([decision 0127](./docs/decisions/0127-room-for-commands-comes-first.md)) |
| `max_global_commands` | `4` | Builds, tests and commands you allowed that run at once, in all projects, at least 1. More wait for their turn, and reviews go first. Builds and tests run at low priority, so your other programs and the agents' reads go first ([decision 0140](./docs/decisions/0140-builds-step-back.md)). As many added tools can be open ([decision 0123](./docs/decisions/0123-commands-wait-for-their-turn.md)) |
| `max_global_small_commands` | `16` | The same for small commands: `git`, and reading, searching and editing files |
| `max_disk_bytes` | `10737418240` | Disk that the agents' worktrees and builds may take, in all projects (10 GiB). Above it, the project's finished worktrees go first, and if that is not enough no agent gets a new worktree; those that run go on. ([decision 0071](./docs/decisions/0071-the-disk-limit-counts.md)) |
| `max_session_tokens` | `2000000` | Tokens for all agents in a day, without those the provider read again from its cache ([decision 0094](./docs/decisions/0094-cached-tokens-count-only-in-the-cost.md)), until you choose another limit in the harness. The count survives closing Ruvi, and goes back to zero with the first thing you ask for on a new day ([decision 0074](./docs/decisions/0074-one-daemon-that-ends-cleanly.md)) |
| `max_session_cost_micros` | `25000000` | Cost for all agents in a day, counted the same way, in millionths of a dollar ($25), until you choose another limit in the harness |
| `max_finished_worktrees` | `8` | Finished worktrees kept for each repository: the agent does not run, no goal needs it and you reviewed all its work. Above it, the next agent to start removes the ones used longest ago. The chat stays, and so does a branch with commits your project lacks ([decision 0070](./docs/decisions/0070-finished-worktrees-are-cleaned.md)) |
| `access_waiting` | `1` | Requests for a command of one agent that wait for you at once. More get the same answer and don't reach you. `0` lets none reach you |
| `access_each_task` | `3` | Requests for a command that reach you for one task of a team, or for one message in a chat |
| `code_map_days` | `30` | Days the code map remembers which commit you saw last, one per project, to show what changed since. `0` saves no commit, and nothing is marked as changed |
| `saved_chats_days` | `30` | Days a chat is kept after its last message, with the numbers of `:HarnessStats`, an idle team after its last change, and an agent's explanations after you last saw them. `0` deletes a chat when its agent ends, and never writes those numbers, a team or an explanation to disk, so they are gone when the daemon ends. In the project's chat each message counts its own days, and with `0` they stay in memory for up to a day. An answer that goes on after Ruvi closes is then kept in memory only |
| `explain_reviews` | `true` | The agent explains each review once, when it opens, and the chat says how much that cost. What it leaves out is asked about once more, and then marked `Not explained`. `false` spends nothing and marks nothing: the map keeps what the harness checked ([decision 0068](./docs/decisions/0068-the-agent-explains-its-review.md), [0151](./docs/decisions/0151-what-the-agent-left-out-is-asked-once-more.md)) |
| `memory` | `{ on = true, off_in = [] }` | What agents find out about a project is kept for the next ones, on your computer only. `off_in` lists the projects without it, as whole paths or from `~/`, and a folder counts for every project inside it. `on = false` turns it off everywhere. For now the harness records which test runs passed, as hashes, and notes which change a test that used to pass failed with. A new conversation starts with the titles of the notes that fit your message, in the project's chat with the others after them, and every agent can search them with its `memory_search` tool. An agent can also write a note with `memory_propose`: a place, or a test command that it saw pass. Only its own task sees it until you say yes, and in the project's chat nobody does. The chat then says `2 notes to look at`: `<CR>` opens them as text, where you change, keep or leave out each one. `t` in the menu lists the notes that the project keeps, to read, change and delete them. Notes go to the agent's AI provider like the rest of the conversation ([decision 0103](./docs/decisions/0103-memory-is-on-by-default.md)) |
| `teams` | `false` | Lets agents propose a team, in Plan or in Build. The harness checks the plan and keeps it as a draft until you answer ([decision 0038](./docs/decisions/0038-a-plan-waits-as-a-draft.md)). Off until a whole team was tried. With it on, what the teams wait for is in Ruvi's pending list as soon as a window opens ([decision 0053](./docs/decisions/0053-the-plugin-starts-with-ruvi.md)) |
| `notify_after_tries` | `[1, 2, 3, 4]` | After how many failed tests of a task you can choose to be told, in `Notifications` ([decision 0097](./docs/decisions/0097-you-choose-what-you-are-told-of.md)) |
| `rules` | `""` | Your own rules for every agent, in all projects, up to 32 KiB (see [Rules for agents](#rules-for-agents)) |
| `max_mutated_functions` | `10` | Changed functions one mutation run breaks |
| `max_search_tokens` | `20000` | About how many tokens of a change an AI reads at once when it looks for problems. Press `f` again for the rest |
| `max_env_secrets` | `1000` | Sensitive values a worktree's `.env` may have, and its `.envrc` as many, counting each line of a value with several, values that look like credentials and those in comments. Above it the agent is not started, and neither when the `.env` can't be read with certainty ([decision 0062](./docs/decisions/0062-reading-env-files.md)). Nor is it when a password, key or token in either has under 6 characters ([decision 0063](./docs/decisions/0063-short-secrets-in-env.md)) |

### Rules for agents

Every new conversation starts with two texts, so you don't have to paste them:

1. **Your own rules,** from `rules` in your config. They count in every project. A change counts the next time the daemon starts: once every Ruvi is closed and no agent works, open one again.
2. **The project's `AGENTS.md`,** the one at the top of the project, as you last saved it. A file that Git ignores doesn't count. When it is a link or longer than 32 KiB, the agent is told to read it instead.

```toml
[plugin.ruvi-harness.config]
rules = """
Talk to me in Portuguese, short and simple. Write code in English.
Fix the cause of a problem, never around it.
"""
```

No agent can change what another one is told: your config is outside its sandbox, and its own edit of `AGENTS.md` counts only after you accept it. Both texts go to the agent's AI provider and use tokens once in each conversation, so leave secrets out. A conversation that already started keeps the rules it began with ([decision 0090](./docs/decisions/0090-every-conversation-starts-with-the-rules.md)).

### Start screen

```toml
# The logo's animation. It plays once and stops.
[plugin.ruvi-harness.config.home]
animation = true  # false shows the finished logo
blinks = 2        # before the h stays lit, 0 to 20
# Milliseconds, 1 to 10000.
type_ms = 140     # each letter of "ruvi"
blink_ms = 600    # each half of a blink
start_ms = 300    # the short waits before typing and before the dots
hold_ms = 520     # "ruvi", once typed
frame_ms = 70     # each frame of the dots, 17 to build the cursor

[plugin.ruvi-harness.config.keys]
switch_mode = "<Tab>"   # Build or Plan, here and in chats
switch_agent = "<C-a>"
# In the menu.
new_agent = "n"         # on the map too, if a letter or digit
map = "m"
pending = "p"
worktrees = "w"
commands = "r"          # what agents may run
notes = "t"             # what the project keeps for its agents
chats = "c"
models = "a"
sign_ins = "s"
limits = "l"
notifications = "o"     # with `teams`
map_model = "M"         # on a card of the map; `m` goes back to the chat
map_limit = "L"         # in the same menu; `l` moves on the map
# The AI models.
change_model = "<C-a>"  # in a chat, while you write
change_limit = "<C-l>"  # the spending limits, in the same place
next_role = "<Tab>"     # in a chat's window of models
back = "<BS>"           # in the start screen's window: back, or use the default
# The saved chats.
open_chats = "<C-o>"    # while you write
delete_chat = "d"       # in the list
# The commands that agents may run.
add_command = "a"
remove_command = "d"
# The notes of the project.
read_note = "<CR>"      # all of it, in its own window
edit_note = "e"         # as text
delete_note = "d"       # asks first
delete_notes = "D"      # those of the same chat, or of every agent: asks first
find_note = "/"
# The map of teams: letters or digits. `a` on a card lists what it can do.
pause_goal = "P"        # or go on with it
stop_goal = "X"         # asks first
pause_agent = "p"       # one agent, or go on with it
stop_agent = "x"        # asks first
write_all = "w"         # to every agent of the goal
accept_task = "y"       # marks work under review as done: asks first
retry_task = "t"        # a new agent for the task
read_goal = "r"         # takes a finished goal off the map
read_all = "R"          # takes them all off
all_teams = "t"         # on the project's card: every team, idle ones too
copy_tasks = "c"        # on the project's card: copy the tasks of TASKS.md to the plan, after your yes
all_waits = "p"         # on the project's card or a team's: everything that waits for you there
allow_call = "y"        # in that window: marks the request, to allow it once
deny_call = "d"         # marks it to be denied
write_command = "w"     # writes the command for an agent that asks for access
show_change = "s"       # shows what changed in a command you allowed
send_answers = "S"      # sends the marked answers
keep_task = "K"         # puts the work of the card in the plan, or changes its task
goal_plan = "o"         # the pages of the goal's plan
goal_tasks = "T"        # what each task of the goal does
start_plan = "y"        # a plan that waits: asks first
refuse_plan = "d"       # asks first
ask_plan = "i"          # asks its agent for changes
edit_plan = "e"         # as text; each :w sends it
undo_plan = "u"         # goes back to the plan before
next_page = "n"         # in the pages of a plan, any key
previous_page = "p"

# `:harness code-map`: letters or digits.
code_map_next = "n"     # the next part that changed
code_map_organize = "o" # puts the parts in other folders
code_map_keep = "y"     # keeps the folders that were suggested
code_map_back = "u"     # goes back to the folders from before

# `:harness teams`. The keys of the cards are a letter or digit that
# Ruvi's `[keymaps.map]` doesn't use.
[plugin.ruvi-harness.config.keys.teams]
accept = "y"
rename = "r"
join = "J"
with = "w"              # the other project that a team works on
add = "p"
remove = "x"
new = "n"
undo = "u"
suggest = "S"           # suggest from the code again
cancel = "c"            # while you choose a team
# In a team.
mark = "<Space>"
split = "s"
send = "m"
take_out = "x"
```

### Agents

Each agent is a `[plugin.ruvi-harness.config.agents.<id>]` table. Ruvi downloads only the drivers you list, checks their SHA-256 and pins them in `packages.lock`.

| Key | Default | Meaning |
|---|---|---|
| `kind` | required | `"driver"`. ACP agents (`"acp"`) don't start: the harness can't check the commands they run ([decision 0017](./docs/decisions/0017-no-acp-agents.md)) |
| `url`, `version` | none | A driver Ruvi installs from its releases |
| `args` | `[]` | Arguments for that driver |
| `command` | none | Program and arguments of a driver you installed yourself, instead of `url`. It must be in a directory of your `PATH` |
| `sites` | `[]` | Sites it can reach, on port 443, and the one where you sign in. Nothing opens a site but this list ([decision 0087](./docs/decisions/0087-only-the-sites-you-list.md)). If its driver needs one that isn't here, the agent doesn't start and the message has the line to write |
| `env` | driver's, or `{}` | Variables. The agent can read them, so no secrets. `HOME`, `PATH`, `TMPDIR`, `GIT_CONFIG_GLOBAL` and the proxy variables are reserved |
| `download` | `true` | Uses the newest version of the driver's program, such as Claude Code, that Ruvi installs and checks ([decision 0059](./docs/decisions/0059-the-program-ruvi-installed-comes-first.md)). `false`: you install it, in a directory of your `PATH` |
| `home_writable` | driver's, or `[]` | Directories in that home it can write, such as `[".agent/sessions"]`. The rest is read-only ([decision 0016](./docs/decisions/0016-read-only-agent-home.md)), and so is a file the driver fixes right inside one ([decision 0093](./docs/decisions/0093-a-fixed-file-in-a-writable-directory.md)) |
| `inject` | `[]` | `{ host, header, value_file }`: a header the proxy adds. `host` must be in `sites` and speak the Anthropic Messages API. `value_file` can't be in your home: the harness sees nothing of it |
| `turn_timeout_secs` | `1800` | Time limit of a turn |
| `permission_timeout_secs` | `300` | How long a tool question waits before it counts as no |
| `max_session_cost_micros` | no cap | Cost cap for each running agent. `5000000` is $5 |
| `max_session_tokens` | no cap | Token cap for each running agent, without cached tokens |

A key you write replaces the driver's default completely.

New `sites` count once the harness restarts: by itself when no agent works, or with `:Harness restart`, which stops the agents at work. A site you remove from every agent closes at once, and one that another agent still lists with that restart.

Agents and the harness see none of your files outside the project, so an agent that needs them doesn't work: `home_files` and `tool_paths` stop it with a message ([decision 0083](./docs/decisions/0083-ruvi-makes-every-sandbox.md)).

A driver can also fix files in the agent's home, such as the settings that turn the agent's own tools off. They are the same for every agent. Neither the agent nor your config can change them ([decision 0028](./docs/decisions/0028-files-the-driver-fixes.md)).

```toml
# With an API key: the agent sees only the placeholder.
[plugin.ruvi-harness.config.agents.claude-api]
kind       = "driver"
url        = "https://github.com/Rue0612/ruvi-harness-claude-driver"
version    = "0.1"
sites      = ["api.anthropic.com"]
env        = { ANTHROPIC_BASE_URL = "http://api.anthropic.com", ANTHROPIC_API_KEY = "placeholder" }
inject     = [{ host = "api.anthropic.com", header = "x-api-key", value_file = "/etc/ruvi/anthropic-key" }]

# A driver you built yourself.
[plugin.ruvi-harness.config.agents.my-agent]
kind    = "driver"
command = ["my-agent-driver"]
sites   = ["api.example.com"]
```

### Tools for agents

You can give every agent more tools. Each is a `[plugin.ruvi-harness.config.tools.<id>]` table, and a program that Ruvi installs from its releases as it does a driver ([decision 0114](./docs/decisions/0114-tools-you-add-speak-mcp.md)).

| Key | Default | Meaning |
|---|---|---|
| `url`, `version` | required | The tool's repository, and which releases |
| `allow` | `[]` | What it may have: `"terminal"` opens terminals inside its sandbox, `"run-project"` runs what the agent built, as `cargo test` does, and `"picture"` draws pictures of what it shows, in a sandbox without the project |
| `idle_secs` | `300` | Seconds without use after which it is closed |

A tool runs in a sandbox like the agents' commands: the agent's worktree, no network, no key or login. If a version needs more than you allow, or the tool isn't installed, no agent starts and the message says what to do. In Plan no tool runs.

Pictures look like your own terminal only if the harness may read its settings and your fonts. Add `"terminal-look"` to the `allow` of `[plugin.ruvi-harness.service]`: it opens `~/.config/alacritty`, `~/.config/fontconfig`, `~/.local/share/fonts` and `~/.fonts`, to read. A tool may need programs that you install, and says which ([decision 0120](./docs/decisions/0120-a-tool-draws-in-a-sandbox-of-its-own.md)).

To write a tool, see [`docs/tools.md`](./docs/tools.md).

### Spend caps

- The turn that reaches a cap finishes, then the agent takes no more prompts. Start a new agent, or raise the limit in the harness.
- A new agent gets a new budget, so only the global caps limit the total.
- Tokens read again from the provider's cache count only in the cost, when the driver tells them apart; otherwise all count. So keep the cost cap too. An AI that reports no cost has only the token cap. Claude Code's cost is its own estimate and needs driver 0.1.2 or later.
- If a capped agent stops reporting its spend, it takes no more prompts.
- Caps are **not a security limit**: they trust the agent's numbers, and one long turn can pass them. Set a hard limit with your provider too.

## Security

- **Agents** see only their worktree, a private home they can't change and the proxy. The proxy allows the `sites` of that agent, and goes out through Ruvi, which opens the same sites to the harness and refuses IP addresses and local networks.
- **API keys** stay in the daemon. The proxy adds yours only to model conversations, and refuses the ones that use server tools such as web search, or content given by link ([decision 0014](./docs/decisions/0014-credential-host-request-rules.md)). A subscription is different: its own program signs in, in a sandbox only for that, and agents read that login without being able to change it ([decision 0058](./docs/decisions/0058-a-login-only-for-the-agents.md)).
- **Saved chats** are plain files that only your user can read. An agent sees its own memory, never a chat's files or another agent's.
- **Commands** such as `cargo test` run with no network, without the agent's API key or login, and with the same hidden `.env` and `.envrc`. Cargo builds without debug info, so an agent takes less of your disk. One file can have up to 256 MiB: a project whose binaries are larger even so can't be built by an agent ([decision 0072](./docs/decisions/0072-small-builds.md)).
- **The harness's service** runs in a sandbox of its own, and only Ruvi opens connections to it. It reaches only the `sites` you list. While you sign in, Ruvi listens on one port of `127.0.0.1` for your browser's answer, and the harness takes only the answer to the page it opened ([decision 0087](./docs/decisions/0087-only-the-sites-you-list.md)). It never runs a repository's Git hooks.

### Secrets

Whatever an agent reads, it can send to its model. These always apply:

- The values in `.env` and `.envrc` files are hidden from it, in the worktree and in Git, except in templates such as `.env.example`.
- It reaches only its `sites`, and its commands have no network.

There is also a check for secrets going out. It only works on requests the proxy can read, so it depends on how the agent signs in:

| Requests | Can the proxy read them? | If one carries a secret |
|---|---|---|
| To the model, with an API key (`inject`) | Yes, each one in full | A sensitive value of the `.env` or `.envrc` at the top of the worktree, or your API key, stops the agent. Text in a known key format, such as a GitHub token, cancels the turn |
| To the model, with a subscription or any other login of the agent's own | No. They are encrypted between the agent's program and its provider | It isn't noticed |
| To any other of its `sites` | Only what isn't encrypted, and almost everything is | It isn't noticed when encrypted |

A pull request that you ask for without a review is checked too: its added lines, file names, title and description ([decision 0155](./docs/decisions/0155-a-pull-request-before-the-review.md)). One that comes from a review you read is not.

Either way, a secret in an ordinary file, such as a password written in the code, is readable by the agent. Keep secrets in `.env` or `.envrc`, and use an API key if you want each request to the model checked. The check doesn't read text inside images ([decision 0065](./docs/decisions/0065-images-go-to-the-agent.md)).

More in [`ARCHITECTURE.md`](./ARCHITECTURE.md) §3 and §7.

## Command line

```sh
ruvi-harnessd [--data-dir PATH] [--shared-dir PATH] [--config PATH] [--exit-when-unused]
```

Data is in `~/.local/share/ruvi/plugin-data/ruvi-harness`. Only Ruvi can start the daemon, because Ruvi makes its sandboxes and opens its connections. It speaks JSON-RPC, one message per line.

There is one daemon for each project, with its own folder. All of them share one folder with the spending limits, what was spent today, the chosen models and the agents' login, so every limit counts for all projects together ([decision 0081](./docs/decisions/0081-one-service-for-each-project.md)).

The open Ruvis tell each other their teams and goals, what their agents do and what waits for you, over sockets in the plugin's data and only in memory. The project's tab has each open project as a folder, with its teams, goals and agents, and the pending list has what waits in all of them. Ruvi's `map_folders_layout` puts the closed ones in tabs or at the side. To answer an agent of another project, go to its Ruvi: `<CR>` says which one it is (decisions [0085](./docs/decisions/0085-open-ruvis-tell-each-other.md), [0143](./docs/decisions/0143-open-ruvis-tell-their-teams.md) and [0144](./docs/decisions/0144-open-projects-are-folders-of-one-map.md)). This is what the `listen-local` permission is for.

## Docs

- [Architecture](./ARCHITECTURE.md), [decisions](./docs/decisions/) and [tasks](./TASKS.md)
- [Brand guide](./docs/brand/README.md)

## Development

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo deny check
```

## Sponsor

Sponsorships pay for the AI and API costs of building Ruvi and its plugins.

[![Sponsor @Rue0612 on GitHub Sponsors](https://img.shields.io/badge/Sponsor-%40Rue0612-ea4aaa?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/Rue0612)

## License

[Apache-2.0](./LICENSE-APACHE) or [MIT](./LICENSE-MIT), at your option.
