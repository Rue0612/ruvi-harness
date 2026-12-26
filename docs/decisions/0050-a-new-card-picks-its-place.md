# 0050. A new card of the project's map picks its place

Accepted, 2026-12-26. Changes [0034](./0034-areas-and-places-on-the-map.md) where a card takes the lowest free number.

**Decision:**
- **A team or goal is put once,** when it first shows on the project's map: in the free place that leaves the most goals with their lines, then the shortest. A team counts from its first goal. Ruvi judges it on a coarse copy of the map.
- **It never moves after that.** A line that would cross shows only with the cursor on it.
- **The daemon keeps the number,** and that it was chosen. `team/set_places` gives teams and goals of one project's map their numbers, all of them or none. Only you can send it, through Ruvi: no sandbox has the daemon's socket.
- **Two cards never have one number.** An idle team that was never put anywhere takes another one when a card needs its number.

**Why:**
- A line that runs behind a card can't be followed, and with numbers given in order, many goals had none left.
- The good place depends on what was on the map then, so it can't be worked out again: it has to be kept. The daemon already has the numbers, so two windows of Ruvi show the same map.

**Rejected:**
- Rows and columns in the daemon: it still knows only a number.
- A file of the plugin: two windows could show different maps.
- A layout library: none starts from cards that should stay where they are.
- Moving cards to uncross lines: not built. In a simulation it linked every goal in 94% of random maps instead of 89%.
