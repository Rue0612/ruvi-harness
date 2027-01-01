# 0050. Teams and goals keep their places on the project's map

Accepted, 2026-12-26. Replaced by [0136](./0136-the-project-and-its-teams-are-open-folders.md). Changes [0034](./0034-areas-and-places-on-the-map.md) where the daemon's number is the lowest free one.

**Decision:**
- **A team takes a place when it first shows,** near the teams it shares goals with: a step or two from each, on a diagonal from them when it can. Never a corner next to the project, which stays for goals, nor far up the middle column.
- **A goal of teams takes the free place nearest to them,** with no card in between where it can.
- **Both are picked once and never move,** also while a team is idle. A line that would cross shows only with the cursor on it.
- **The daemon keeps the number of that place,** and that it was picked. `team/set_places` gives teams and goals of one project's map their numbers, all of them or none. Only you can send it, through Ruvi: no sandbox has the daemon's socket.
- **Two goals never have one number, and no two cards one picked place.** A team never put anywhere only has a number, which stands for no place.

**Why:**
- A goal beside its teams, and teams beside those they work with, have short lines you can follow. In 360 random maps, placing teams this way gave about 15% fewer corners; some maps stayed equal or got a little worse.
- A place worked out again after a restart moves when an earlier goal left.

**Rejected:**
- Teams in the order their numbers were given: partners end up across the map.
- Judging each free place on a copy of Ruvi's map: it linked 89% of random maps instead of 86%, with long lines and goals far from their teams.
- Moving cards to uncross lines: not built.
- Rows and columns in the daemon: it still knows only a number.
- A file of the plugin: two windows could show different maps.
