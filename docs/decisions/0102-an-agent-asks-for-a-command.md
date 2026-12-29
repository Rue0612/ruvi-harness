# 0102. An agent asks for a command, and you write it

Accepted, 2026-12-29. Follows [0101](./0101-commands-you-allow-are-exact.md) and changes one line of it. Design: [`docs/access-design.md`](../access-design.md).

**Decision:**
- **The agent only says why,** with the `request_access` tool: one text of up to 300 characters. It is shown to you as a quote. It never fills the field, runs or decides anything.
- **You write the command,** then see it alone before you allow it: only this time (selected at first) or always in this project. The harness names each file in it that isn't the same as in your project, and then allowing isn't what is selected.
- **A yes is for what you read.** When a file of the command changes between the two, the daemon refuses the yes and asks you to look again.
- **The agent's answer is always the same:** the request was noted. It isn't told whether you saw it, said no, or had too many. What you allow is in the news of its next turn, and in `allowed_command`.
- **Few reach you:** one waits for each agent (`access_waiting`), and three for each task, or for each message in a chat (`access_each_task`).
- **Only this time** is one run, by that agent only, before the end of the first turn that hears of it. It is kept in memory. **Always** is for every agent of the project, in the list of 0101.
- **In a team** a request waits as long as it takes, like the questions of [0049](./0049-a-team-waits-for-your-yes.md). A yes opens the agent again, with the task it had.
- **Both tools are always there,** also with nothing allowed and in Plan mode, where they refuse ([0104](./0104-plan-mode-has-the-same-tools.md)). 0101 hid `allowed_command` until there was a command. The agent now has to know that it can ask, so there is nothing left to hide, and a list of tools that never changes keeps its cache.

**Why:** an agent that asks for a command by name teaches you to say yes. One that says what it needs leaves the choice with whoever answers for it.

**Limits:**
- You can still copy a command out of the agent's reason. The label over it says who wrote it.
- The harness tells you that a file differs from yours, and not how. The question about a changed file will show that.
- A request of a chat is in memory, so it ends with the daemon.
- The agent of a chat hears of a yes with your next message. Nothing starts its turn but you.

**Rejected:**
- Let the agent suggest the command, ready to allow: the shortest way to a yes nobody read.
- Tell the agent of a no: it would ask again in other words.
- Ask in a card with a text field inside the chat, as first drawn: Ruvi's questions have choices only, and its windows already have a field ([Ruvi 0098](https://github.com/Rue0612/ruvi/tree/main/docs/decisions)). The card in the chat opens the window.
