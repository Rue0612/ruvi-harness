# 0106. Each turn writes the state of its chat's work

Accepted, 2026-12-29. Changed by [0110](./0110-one-chat-for-each-project.md): the agent of the project's chat reads what the capsules say.

**Decision:** when a turn ends, the daemon writes the chat's `TaskCapsule` with code, so it costs no tokens.

- **What it says:** the goal (the chat's title), the Git tree the work is on and the tree of the files now, the paths that changed, the symbols edited, how each `cargo` and `verify` command last ended, the provider's session, the number of turns, and why it stopped when the plan ran out. Every list has a limit.
- **Accepted code** is in both trees, so the changed paths are only what is still to review.
- **It is the chat's.** It is `capsule.json` in the chat's private directory, and it goes with the chat. With `saved_chats_days = 0` it is only in memory.
- **No agent can read it,** and `collective_read_capsule` stays hidden: a capsule has the goals and files of another chat.
- **Its `task_id` is never used again.** An agent's id is free again once its chat is gone, and what a task leaves behind, such as a note, must not pass to the next one. The chat gets it when its first turn starts, so what the agent leaves behind during that turn can name it too.
- **Nothing of the files is kept.** Git has to write objects to know the tree, so it writes them in a directory that is deleted at once. The harness's repository is never cleaned, and would keep what an agent wrote and took back. So the tree's id can be compared, but its files are in Git only after a checkpoint.
- **A problem never fails the turn.** The daemon logs it, and the next turn tries again.

**Why:** the project's chat, the memory and a change of provider all need to know where the work stands. Asking the agent costs tokens, and it can be wrong about it.

**Cost:** some Git commands at the end of each turn. In a worktree of 5,000 files with one changed, about 0.6 s in a debug build.

**Rejected:**
- A summary written by a model: it costs tokens and loses track of the files.
- The `capsules/` directory of `collective`: `collective mcp` shows all of it to any tool that asks, and its files don't expire.
- A checkpoint after each turn: it would put unfinished work in the agent's history, and keep it.
