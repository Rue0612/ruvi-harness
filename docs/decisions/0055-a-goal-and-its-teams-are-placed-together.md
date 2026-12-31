# 0055. A goal and its new teams are placed together

Accepted, 2026-12-26. Replaced by [0136](./0136-the-project-and-its-teams-are-open-folders.md). Changes how [0050](./0050-a-new-card-picks-its-place.md) picks a place; the places are still kept the same way, and no card moves.

**Decision:** when a goal shows on the project's map, the plugin tries free places for it together with those of the teams it brings, and takes the set with which the whole map reads best. It judges a map with a small line model of its own: a card is one point of a grid and a gap another, and a line costs its length, its corners and the lines it crosses. A team that comes with no goal of the map is judged the same way.

A new card stays within four rows of the middle, as far as the rule of 0050 went; it goes further only when no place there is free.

**Why:** placing the teams first fixed them before anyone knew where the goal would fit. On 60,000 random maps, hidden lines fell from 7.6% to 4.1% and maps with every line shown rose from 52% to 72%. A map can still come out worse than before (26%), mostly by luck: no rule knows the goals to come. The model agrees with Ruvi's real lines and needs no screen size.

Without the four rows, cards drifted up to eight rows away as goals came and went. With them, on 12,000 random maps, maps with every line shown rose from 68% to 74%.

**Rejected:**
- Guessing the goals to come, by past partners or made-up ones: the same or worse.
- More places tried for each card: the same.
- Asking Ruvi for its real lines: a new message for one or two points, and places would depend on the terminal's size.
- A layout crate: the model is small, and these move cards.
