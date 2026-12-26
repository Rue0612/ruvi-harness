# 0050. A goal keeps its place on the project's map

Accepted, 2026-12-26. Changes [0034](./0034-areas-and-places-on-the-map.md) where the daemon's number is the lowest free one.

**Decision:**
- **Teams take the four sides of the project, then go further out.** The corners next to it stay free for goals. A team's place follows from its number.
- **A goal of teams takes the free place nearest to them,** with no card in between where it can. It is picked once and never moves. A line that would cross shows only with the cursor on it.
- **The daemon keeps the number of that place,** and that it was picked. `team/set_places` gives goals of one project's map their numbers, all of them or none. Only you can send it, through Ruvi: no sandbox has the daemon's socket.
- **Two goals never have one number.** Teams count apart.

**Why:**
- A goal beside its teams has short lines you can follow.
- A place worked out again after a restart moves when an earlier goal left.

**Rejected:**
- Judging each free place on a copy of Ruvi's map: it linked 89% of random maps instead of 86%, with long lines and goals far from their teams.
- Moving cards to uncross lines: not built.
- Rows and columns in the daemon: it still knows only a number.
- A file of the plugin: two windows could show different maps.
