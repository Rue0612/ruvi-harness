# 0133. Any chat goes to its card

Accepted, 2026-12-31. Builds on [0128](./0128-one-tab-for-the-project.md).

**Decision:** `m` in the chat of any agent goes to its card in the project's tab, in the view that you used last. Before, only the chats of a team did, and the others opened the tab where you had left it. `<CR>` on the card and `m` in the tab go back to the chat, as before.

An agent without a card, such as one that rests, still opens the tab where you left it. So does the project's chat, unless the line of an agent is selected.

**Why:** the chat and the card are the same work. Going from one to the other should not need a search.
