# 0130. The project's chat, about one goal

Accepted by Rue, 2026-12-30, with the drawings of a team's screen. The line over the box needs Ruvi's [0141](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0141-the-chat-has-a-subject.md).

**Decision:** a message to the project's chat can be about one goal of a team. `agent/prompt` takes its id in `goal`.

- **`<CR>` on a goal's line opens the chat about it** ([0136](./0136-the-project-and-its-teams-are-open-folders.md)). The chat is made when the project has none. A line over the box names the goal until you press `<BS>` in the empty box, and each message keeps the name over its text, also in the saved chat. The pages of its plan are on `o` (`goal_plan`). A plan that waits for your yes opens as before.
- **Code tells the AI how the goal is doing,** before your message: its name, state and how many tasks are done, then a line for each task with its name, what it is for, its state, its agent, what it waits for, and the tool and the one-line summary of a call that needs your yes. It is told again with each such message, because it changes between two of them.
- **A message without `goal` is about the whole project,** as before, also right after one about a goal. It is one chat and one conversation.
- **It only answers.** No tool of this chat adds a task or changes a plan. `open_agent` ([0117](./0117-the-projects-chat-opens-agents.md)) is refused while it answers about a goal, and stays in the list of tools, which keeps the provider's cache.
- **What it can't be about is refused before an agent starts:** a goal that is gone, one of another project, and a plan that still waits for your yes, which you open instead. Any other chat refuses `goal`.

**Changes what was accepted before:**

| Before | Now |
| --- | --- |
| The AI of this chat gets one line for each goal ([0110](./0110-one-chat-for-each-project.md)) | With a message about a goal, it also gets the names of that goal's tasks, what each is for, who waits for what, and what an agent wants to do |

It gets no code of the tests that judge the tasks, no whole input of a call, and no messages of the agents.

**Why:** "what is still missing here?" needs the tasks, and you are looking at the goal when you ask. An orchestrator for each goal would read the project again each time, and two could give opposite orders about one file.

**Rejected:**
- A tool that reads a goal's tasks: one more call for each question, and the AI has to guess which goal you mean.
- Tell every goal's tasks at the start of a conversation: more tokens for each question, and old by the second one.
- Let it open agents for the goal: they would work beside the plan, on files that its tasks own.

**Limits:**
- A goal of another Ruvi's project has no such action: that project's chat is in its own Ruvi.
- In an older Ruvi the chat opens, says which Ruvi decision it needs, and talks about the whole project.
- A plan has at most 24 tasks, so these lines are short, but each message about a goal pays for them.
- The lines are from the start of the answer. What changes meanwhile comes with the next message.
- A new conversation gets the last messages without the goals they were about.
