# 0126. What needs you is a card of its own color

Accepted, 2026-12-31. Extends [0023](./0023-map-of-agents.md), [0113](./0113-the-plan-as-map-and-board.md) and Ruvi's [0129](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0129-a-strong-color-on-a-map-needs-you.md) and [0130](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0130-ruvi-marks-the-changes-of-a-review.md).

**Decision:**
- **The harness says which cards wait for you** (`waits`), and Ruvi draws and counts them: `▲ N need you` on the first line, and `Ctrl-n` for the next one. The first lines of the harness no longer count them too.
- **They are:** a task in review on the board of the plan, an agent that waits on the agents' map, and a task of a team that waits for your yes, your review or your help.
- **Each thing to answer is marked once,** also when its goal is drawn in several teams. A card that only holds it, such as a team or a project, says how many in words.
- **A column of the board has the color of its status.** `Free` is now `Can start`, and `Doing` is `Working`, on the maps too.
- **On the review map, a change sends its kind as its style,** so its bar is green, blue or red. Where the path alone says that a file runs on its own, `can run` is Ruvi's to mark. The harness writes it everywhere else: scripts, build code that a `Cargo.toml` names (a macro's box may say it twice), the box of a folder, and a file that is not in the review.

**Why:** yellow meant several things at once, so nothing stood out. Ruvi can only give a strong color to what waits if it knows which card that is.

**Limits:** needs a Ruvi with its decisions 0129 and 0130. An older one ignores `waits`, shows no count of what waits, and doesn't mark `can run` on the box of a change. The first box still counts the files that can run.

**Rejected:**
- Marking the teams and projects that hold what waits: the count would be wrong, and `Ctrl-n` would stop twice for one answer.
- Leaving all of `can run` to Ruvi: it doesn't look at scripts and folders the way the harness does, so a warning would be lost.
