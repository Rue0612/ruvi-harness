# 0044. The screen that confirms the teams of a project

Accepted, 2026-12-26. Details [0034](./0034-areas-and-places-on-the-map.md) and [0037](./0037-areas-suggested-from-the-code.md). [0153](./0153-a-team-of-two-projects.md) adds the other project of a team.

**Decision:**
- **`:Harness teams` is a map of cards:** the project in the middle and a card for each team, in the same place as on the team map. With no confirmed team, it starts with the ones the code suggests.
- **Every change is a draft in the plugin.** Only the answer to its last question sends `team/set_areas`. Closing the map keeps the draft until Ruvi closes, and nothing of it is written to disk.
- **The daemon checks each change:** `team/count_files` applies the rules of `team/set_areas` and counts the files of each path in the last commit. It changes nothing. A name or path it refuses never shows.
- **A path has one team.** Adding it to one takes it from the other.
- **Joining and sending ask for the other team on the map:** then `<CR>` on a card chooses it, and nothing else works until you choose or cancel.
- **What is in a team is a window over the map,** with one line for each path.
- **With confirmed teams and no change, it is the list of all of them:** each card says its files and goals instead of a folder. Opened with `t` on the team map, closing it goes back there: `q`, and also `-` on a Ruvi whose `ui/flow/open` takes `back`. An older Ruvi ignores the field.

**Why:**
- The names come from folders, so you will change some. That must cost a key, not a file to edit.
- With the rules only in the daemon, the plugin can't accept what the daemon refuses at the end.

**Limits:**
- Files are counted in the last commit. A new file counts after you commit it.
- When a team was removed or joined, a later one may move to its place once you confirm.

**Rejected:**
- Saving each change at once: running goals would see a half-changed list.
- A file to edit by hand: you would type paths that the screen already knows.

**Not here:** asking a model to change the teams.
