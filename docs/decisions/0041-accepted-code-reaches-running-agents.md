# 0041. Accepted code reaches the agents that run

Accepted, 2026-12-26. Code that went to a pull request is not sent: see [0147](./0147-a-chat-goes-on-the-same-pull-request.md).

**Decision:** when you accept a change, the other running agents of the project get it between two of their steps. The harness keeps no record of it.
- **Only the change travels.** The plugin sends each file's text before and after the accept (`agent/accepted`), and the daemon joins the difference into the agent's own files, in its Zone C. Your other edits stay with you. Undoing the accept sends the opposite change.
- **Between steps** means before a turn, or before the next harness tool runs. No file changes while one of those tools runs.
- **It isn't the agent's work.** On its branch the change is a commit of its own, marked `Ruvi-Harness-Accepted: yes`. A review starts with it already in, so you never review the same code twice. What the agent had not committed stays uncommitted.
- **The agent is told** which files changed. If it had read a symbol of them with `read_symbol` or `read_slice`, it gets the declaration it read and the new one, never a comment or a body.
- **Instruction files wait** for the agent's next start: `AGENTS.md`, `CLAUDE.md` and agent settings.
- **A new agent starts from your saved files,** committed or not, without what Git ignores. What you had not committed goes into one marked commit at the start of its branch, so no review shows it. This also holds for a team's agents, and for a chat whose branch is gone.
- **A file that doesn't fit is left as it is.** The agent is told, and the review joins it.

**Why:**
- An agent that works on old code finds out in your review, when its work is done.
- A commit on the agent's own branch goes away with it, so nothing can drift from your files.

**Cost:**
- What the agent reads with its own tools isn't seen: it hears the file's name, without the declarations.
- An agent that never calls a harness tool gets the code at its next turn.
- If you edit a file before the plugin has read it, right after an accept, that file isn't sent.
- What waits is in memory. After the daemon restarts, an agent gets the accepted code only if you open a new one.
- An agent can read new files that you saved and never committed, and so can its model's provider. A file that must not leave your computer belongs in `.gitignore`.
- A copy of those files stays in the harness's own repository ([0084](./0084-a-repository-of-the-harness.md)).
- Accepted code that you have not saved isn't in a new agent's files.
- `:Harness new`, a worktree you use by hand, still starts from your last commit.

**Rejected:**
- A branch or list of accepted code to update every agent from: see [0029](./0029-proofs-on-your-files.md).
- Merge your last commit into the agent's branch: it misses accepted code until you commit.
- Start a new agent from your last commit: it misses what you just accepted, and nothing would bring it later.
- Interrupt the agent: a turn cut short is paid twice.
