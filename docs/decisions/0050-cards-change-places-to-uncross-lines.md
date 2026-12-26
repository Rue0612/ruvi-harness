# 0050. A card of the project's map can change places

Accepted, 2026-12-26. Changes [0034](./0034-areas-and-places-on-the-map.md) where it says a number never changes.

**Decision:**
- **Cards move as little as they can.** A new one takes the free place that leaves the most goal lines clean. Only when a line would cross do others move, the fewest possible, a swap of two neighbours first. Nothing moves while you go around the map, and the map shows what moved.
- **What still crosses** shows only with the cursor on it.
- **The daemon keeps the new numbers.** `team/set_places` gives teams and goals of one project's map their new numbers, all of them or none. Only you can send it, through Ruvi: no sandbox has the daemon's socket.
- **Two cards never have one number.** The daemon checks it, but still knows no rows and columns.

**Why:**
- A line that runs behind a card can't be followed, and with many teams fixed places leave most of them like that.
- The daemon already has the numbers, so two windows of Ruvi show the same map.

**Rejected:**
- A file of the plugin: two windows could show different maps, and one could undo the other.
- A layout library: none starts from cards that should stay where they are.
