# 0110. One chat for each project

Accepted by Rue, 2026-12-29, as the second of seven steps. The chat answers questions here. Opening agents from it, answering their permissions in it, teams and notes come in later steps.

**Decision:** each project has one chat, `Project chat`, where you ask about all of it.

- **`:Harness` goes to it,** where you left it. The first time, the start screen takes your first message. `<leader>hn` still opens a separate agent, with a command of its own, `:HarnessNew`. Ruvi's first screen (`home = "ruvi-harness"`) starts a separate agent too, as before.
- **It only reads.** Its agent sees your files as you saved them, in a worktree that its sandbox can't write to. The daemon forces Plan and answers no to every permission, whatever the client asks for. Its tools are a fixed list, so a new tool of the harness is not one of its tools until someone adds it. None edits, runs a command, approves, accepts, merges or changes a limit.
- **Its agent runs only while it answers you.** It starts with your message and ends with the answer, so it takes none of the places for agents and has no card on the map. The spending limits count it like any other.
- **Its AI is the `Orchestrator`** of the AI models window. Without a choice it is the default, then the agent started last, then the first one of the config. `<C-a>` in the chat changes that same choice.
- **One conversation for you, many short ones for the AI.** The provider's conversation goes on while you talk, which keeps its cache. A new one starts with your first message after an hour, after 60,000 tokens (40 answers when the agent reports no tokens), or with another agent. It never changes in the middle of an answer.
- **A new conversation is told by code, never by a model:** your rules and `AGENTS.md` ([0090](./0090-every-conversation-starts-with-the-rules.md)), one line for each goal and open agent, the titles of the notes you kept ([0157](./0157-notes-in-the-projects-chat.md)), and the last messages as they are, up to 16 KiB. Files it read, outputs and thoughts are left out. `chat_search` finds older messages.
- **`project_status` says how the work is going,** from the capsules ([0106](./0106-each-chat-has-a-capsule.md)): the goal, the state, the paths that changed and how the last checks ended. It never gives another chat's messages.
- **Each message expires alone,** `saved_chats_days` after you or the agent wrote it. The daemon notes the time, not the client. The provider's own files go in the first hourly cleaning after the conversation rested.
- **With `saved_chats_days = 0` no message of this chat is saved to disk.** They are in the daemon's memory for up to a day, or until it ends. The provider's program can still write its own files while it answers, in its private directory, which is deleted when the answer ends.

**Changes what was accepted before:**

| Before | Now |
| --- | --- |
| An orchestrator would wake only for what happens in a team | It also wakes when you write |
| Any number of equal chats in a project | One of them is the project's |
| `:Harness` starts a new agent ([0022](./0022-start-screen.md)) | It opens the project's chat, and `:HarnessNew` starts an agent |
| The AI's conversation lives as long as its chat ([0024](./0024-saved-chats.md)) | In this chat only, it is thrown away and starts again |
| A chat expires as a whole ([0024](./0024-saved-chats.md)) | In this chat only, each message expires alone |
| Nothing starts an orchestrator ([0042](./0042-choosing-the-ai-model.md)) | It answers in this chat |
| No agent can read a capsule ([0106](./0106-each-chat-has-a-capsule.md)) | The agent of this chat can, through `project_status`. Its AI provider then gets the goals and file names of the project's other chats |

**Why:** you had to open a chat for each question and remember which one knew what. A long conversation also costs more with every message, because the model reads all of it again.

**Rejected:**
- A summary written by a model when the conversation starts again: it costs tokens and forgets things without saying so.
- Keep the agent running between messages: it would hold a place and memory, and wait for nothing.
- Read your directory itself instead of a worktree: the agent would see ignored files, such as `.env`.
- Leave the write tools listed and refuse them, as in Plan mode ([0104](./0104-plan-mode-has-the-same-tools.md)): that keeps the cache when the mode changes, and this chat has only one mode.

**Limits:** 1 hour, 60,000 tokens and 40 answers are estimates, not measured yet. Size is estimated from what an answer spent and how many tools it called.
