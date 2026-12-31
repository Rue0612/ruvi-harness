# 0136. The project and its teams are open folders

Accepted, 2026-12-31. Rue approved the look, from the drawings of an open team, of a project without teams and of a project with teams. Needs Ruvi's [0140](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0140-a-map-can-be-an-open-folder.md). Replaces the maps of [0039](./0039-the-map-of-teams.md), and with them the places of [0050](./0050-a-new-card-picks-its-place.md) and [0055](./0055-a-goal-and-its-teams-are-placed-together.md) and the key of [0056](./0056-a-key-tidies-the-map.md).

**Decision:** the view `Teams` of [0128](./0128-one-tab-for-the-project.md) is a folder that fills the tab.
- **The project** has its busy teams inside, each a closed folder, then its agents of no team and `Other tasks`. A project without teams is the folder of its agents.
- **A team** opens over it. Each goal is a line: how far it is, how many tasks did not start, and which other teams work on it. Under the line are only the agents that work now, that you paused or that need you. Agents of no goal are under `No goal`, tasks that nobody works on under `Other tasks`, and a plan that waits for your yes is a line at the end.
- **What is done or waits is a number.** `T` on a goal says what each of its tasks does.
- **A goal has no map of its own.** On the board and the timeline its card is one piece of work, and `<CR>` there goes to its line, among its agents.
- **An agent of a goal is in one team,** that of its task. A goal of several teams has a line in each.
- **The projects of other Ruvis** are closed folders beside this one, on a map around it. Without any, there is no such map.
- **Cards stand in one order:** teams and goals as the harness's service lists them. A card that comes or goes moves only those after it.

**Why:** a hub with lines to each card repeats that every card belongs to it, and takes the room of the cards. One screen now says what took three: the team, the goal and who works on it.

**Cost:**
- Ruvi 0.5.0 and older refuse these cards, and the tab then says which decision it needs.
- `tidy_map` and `untidy_map` are gone: a config that sets one has to drop it.
- `team/set_places` stays in the service and is not used by the tab.

**Rejected:**
- All the tasks of a goal as cards: those of three goals don't fit a screen, and most of them wait.
- Keeping the places for the cards of a folder: rows fill in order, and a gap would look like something is missing.
