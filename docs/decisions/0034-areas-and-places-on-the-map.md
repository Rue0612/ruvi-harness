# 0034. The areas of a project, and the place of each card

Accepted, 2026-12-26. Details [0032](./0032-permanent-teams-and-stuck-agents.md).

**Decision:**
- **An area is a folder for goals:** a name and the files and directories it looks after. `team/areas` reads those of a project, and `team/set_areas` replaces them. Only you can send it.
- **You choose the area of a goal** (`area` in `team/start`), or none. The files its tasks own add the others, with no model. The closest directory wins.
- **Areas stay in `<data dir>/areas/`,** one private file for each project, until you change them. Nothing is read from the repository.
- **An area with a goal on the map can't go.** You can rename it and change its paths; only new goals use the change.
- **Each card has a number on its map,** the lowest one free when it appears. It stays while the card exists, also after a restart. Ruvi picks it once for a team or goal of the project's map ([0050](./0050-a-new-card-picks-its-place.md)).
- **Each map counts by itself:** areas and the goals that link several of them, or none, on the project's map, goals on the map of each area, tasks inside their goal. The plugin turns a number into a place on the screen.

**Why:**
- You learn where each card is, so it must not move when another one goes.
- One count for the whole project would leave gaps on an area's map.

**Rejected:**
- The area of each task in the plan: a model would write it, and the files already say it.
- Rows and columns in the daemon: the plugin knows the size of the screen.

**Not here:** the harness suggesting areas from the code ([0037](./0037-areas-suggested-from-the-code.md)), and the screen that confirms them ([0044](./0044-the-screen-that-confirms-teams.md)).
