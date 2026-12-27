# 0076. A review holds deleted files

Accepted, 2026-12-27.

**Decision:** a file the agent deleted is in the review, as a deletion (Ruvi decision 0029). It has one card on the map for the whole file, `y` accepts, `n` rejects, and Ruvi moves it to the trash only when you finish.

**When it is proposed:** your file is still, byte for byte, the text the agent started from, it has no unsaved changes, and no link leads to it. Otherwise your file stays and is listed for `git merge` with the reason. If you don't have the file anymore, only the map says so. Ruvi checks again at the end, and also keeps a file Git ignores.

**Renames** are two cards, the new file and the one that goes, each with its own answer. Each says where the other end is: by symbol for Rust, and for other files when the text is the same and could only have gone to one place.

**Never a deletion:** a file that became a link or a submodule. It is listed as that.

**Why:** a deletion left out of the review was easy to miss, and it had to be merged by hand.

**Rejected:**
- One card for each symbol of the file: you can't keep half of a deleted file, and you'd answer many times.
- One answer for a rename: rejecting only the deletion, or only the new file, is a valid wish.
- Joining a deletion with your changes: no answer keeps both.

Needs a Ruvi with decision 0029 built. An older one refuses the whole review.
