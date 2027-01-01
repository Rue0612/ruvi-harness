# 0112. You see and remove what you allowed

Accepted, 2026-12-29. Follows [0101](./0101-commands-you-allow-are-exact.md) and [0102](./0102-an-agent-asks-for-a-command.md), and changes two lines of them. Design: [`docs/access-design.md`](../access-design.md).

**Decision:**
- **A window lists the commands of the project,** and since when you allow each one. You add and remove them there. No agent reaches it, and a command is never cut to fit.
- **One that you add is allowed as it is in your project,** not in an agent's worktree. You wrote it and you know the files, so nothing is asked.
- **One that you remove is gone at once,** with the questions about it. A run that started goes on to its end.
- **When a file of an allowed command changed, you are asked.** The window shows what is different from what you allowed. You allow it once, always with the new file, or not. Once leaves the list as it was.
- **You always read the whole change.** Lines that stay the same are counted, never the others, and a character that draws nothing shows as its code. Above 5,000 lines or 512 KiB nothing is shown, and then it can't be allowed.
- **Nothing is selected when there is something to read.** The cursor starts on the first line of the change, where `<CR>` does nothing.
- **It counts as a request** in the limits of 0102, and the agent hears the same whether you are asked or not.
- **A new command shows the same way** how its files differ from those in your project.

**Changes:**

| Before | Now |
| --- | --- |
| [0101](./0101-commands-you-allow-are-exact.md): a changed file stops the command until you allow it again, and nothing asks | It stops, and you are asked |
| [0102](./0102-an-agent-asks-for-a-command.md): the harness says that a file differs from yours, and not how | It shows how |

**Why:** a list that you can't see is one you forget. And a question that only says that a script changed teaches you to say yes.

**Limits:**
- The file may have changed through you, through a merge or through the agent. The harness doesn't know which, and doesn't say.
- A command that you allowed once and whose file changed only stops. The agent asks for access again.
- What a named file calls is still not watched (0101).

**Rejected:**
- Show the change in the chat's card, as first drawn: a card takes 2,000 characters without colors, and a longer change would have to be cut. The card opens the window, as in 0102.
- A library for the comparison: it is a hundred lines, and a wrong one would only show more lines than needed, never fewer.
- Ask before removing: you can add it again.
