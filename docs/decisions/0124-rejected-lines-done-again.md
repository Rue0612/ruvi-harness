# 0124. Lines you rejected come back when the agent does them again

Accepted, 2026-12-30. Extends [0029](./0029-proofs-on-your-files.md).

**Decision:**
- A review joins the agent's work with your file from the agent's last review on. If that doesn't join, the daemon tries older versions of the file as the common one, the newest first, back to where the agent started. It takes the first that joins.
- It does so for `review/join` and for the tests of a review, so they run on the text that the review shows. Accepted code on its way to an agent, and the works of a team, join as before.
- At most 8 versions are tried: the 7 newest, and the one the agent started from.
- If none joins, the file is listed with the first reason, to be copied by hand. That is what happens when you changed the same lines yourself.

**Why:** after you reject a change, your file doesn't have it, but the version from the last review does. So each correction you asked for touched lines that only the agent had, and was refused as a conflict. It was the same when you asked for one in the chat with the review still open. An older version of the agent's file has your lines, so it is the right one to compare with.

**Limits:**
- With an older version, other parts of the file that you rejected and the agent kept are in the review again. Without a conflict they stay out, as before.
- Your own edits are never lost without you seeing it: a join keeps them, or isn't made.

**Rejected:**
- Always join from where the agent started: everything you rejected would come back each time.
- Take the agent's side of each conflict: it would offer to delete what you wrote.
- Keep the text of your file after each review: one more record to follow undo, commits and edits by hand, which 0029 avoids.
