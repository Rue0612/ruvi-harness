# 0125. Reviews still wait after Ruvi closes

Accepted, 2026-12-30. Extends [0020](./0020-chat-blocks-and-pending.md) and [0024](./0024-saved-chats.md).

**Decision:**
- A saved chat whose agent did work that you have not reviewed says `to review` in the list of chats, and counts in `N pending`. In the pending list it is a `review`, and `<CR>` opens the chat, which opens the review again.
- The daemon answers `chat/waiting` with those chats. It compares each agent's branch and worktree with the commit your reviews got to, which it already kept. Nothing new is saved.
- Left out are chats with a tab, which show their own review, agents in the middle of a turn, whose end opens one, and chats of a team, whose goal says what waits.
- The plugin asks again only when a chat opens, closes or is deleted, or when an agent without a tab starts, stops or ends a turn.

**Why:** a review lives in Ruvi, so closing Ruvi loses it. Opening the chat brought it back, but nothing told you which chat: with several agents, finished work could be forgotten.

**Limits:**
- The mark says that there is work, not how much. A change that leaves every file as it was also counts, until you open the chat.
- While the harness's service is off, nothing is counted. It starts when you first use the harness.

**Rejected:**
- A field in `chat/list`: the start screen asks for that list too, and Git would slow it down.
- Open every review when Ruvi starts: many tabs nobody asked for.
- Keep the open reviews in a file: one more record that can disagree with Git.
