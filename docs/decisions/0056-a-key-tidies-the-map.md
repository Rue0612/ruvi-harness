# 0056. A key tidies the project's map

Accepted, 2026-12-26. Replaced by [0136](./0136-the-project-and-its-teams-are-open-folders.md). The only time a card that has a place moves ([0050](./0050-a-new-card-picks-its-place.md)).

**Decision:** on this Ruvi's project map, `T` moves the few cards that make the map read best: at most two moves, each a card to a free place or two cards swapping, judged as in [0055](./0055-a-goal-and-its-teams-are-placed-together.md), never further from the middle than the map already reaches, and only when a move saves about a second of reading. `U` puts the last tidy-up back. An idle team's place and the cards of agents without a team stay. The daemon keeps the new places with `team/set_places`. What can be put back is kept only in memory, until Ruvi closes.

**Why:** a map that only grows gets worse, and moving cards helps much more than any rule for new ones: on 60,000 random maps a prototype of this rule raised the maps with every line shown from 72% to 87%, moving 1.8 cards of 10.5 on average. You press it, so nothing moves under your eyes.

**Rejected:**
- Moving cards by itself: cards must be where you left them.
- Rearranging every card: better lines (95%), but 9 cards of 10.6 move, too many to find again.
- Saving what can be put back: a history on disk for a few seconds of use.
