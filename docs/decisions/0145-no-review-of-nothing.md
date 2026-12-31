# 0145. No review of what you already have

Accepted, 2026-12-31. Extends [0029](./0029-proofs-on-your-files.md) and [0124](./0124-rejected-lines-done-again.md).

**Decision:**
- A file whose text you already have, in the open buffer or on disk, is not in a review. Its card on the map says so. That holds before and after the join.
- When that is so for all a turn changed, no review opens, and the chat says `Nothing changed: your files already have this work.` The next review starts after that work.
- The review still opens, with nothing to accept yet, while another open review of the project changes one of those files. If you accept that one, this one shows the difference.
- A file whose permissions are all that changed is listed as one to copy by hand. A review can't change permissions.
- A new empty file that you don't have is a change.

**Why:** a review compared the agent's work with its last review, not with your files. After a rejection, an agent that wrote back the text you had accepted got a review with "1 change" and nothing to accept.

**Limits:**
- A team's task whose work you already have gets no review to accept. You mark it as done on the map.

**Rejected:**
- Leave it to Ruvi to refuse an empty review: it doesn't know what the agent did, so the chat couldn't say why.
- Never open one without a difference: undoing what an open review proposes would be lost once you accept that review.
- Count such a task as accepted: only you start the tasks after it.
