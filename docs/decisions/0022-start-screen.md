# 0022. The harness has a start screen

Accepted, 2026-12-24. Uses Ruvi decision 0041. Changed by [0110](./0110-one-chat-for-each-project.md): `:Harness` opens the project's chat, and `:HarnessNew` or `<leader>hn` opens this screen for a new agent.

**Decision:**
- **`:Harness` opens a home tab** with one text box. What you write starts a new agent, in a chat of its own, and is its first message. If the agent can't start, the text goes back to the box and the reason shows under it.
- **It opens with the agent started last**, in Build. The daemon keeps that agent's name in its data directory and nothing about what you wrote.
- **Build and Plan** go to the daemon with every message, as `mode`. The daemon enforces Plan, not the screen. Each chat keeps its own.
- **Everything shown is real:** agents, worktrees and what waits for you are counted, never guessed.
- **The logo moves once and stops**, so an idle Ruvi uses no CPU. `home.animation = false` turns it off.

**Why:** starting an agent took two commands and an id you had to know.

**Rejected:**
- The list of worktrees as the first screen: it says what exists, not what to do next. It is `:Harness list` now.
- Offering agents of kind `acp`: they don't start ([0017](./0017-no-acp-agents.md)).
- Remembering Plan between starts: a mode you forgot about would change what an agent may do.
