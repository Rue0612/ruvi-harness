# 0039. The map shows the teams, their goals and their agents

Accepted, 2026-12-26. Its maps are replaced by [0136](./0136-the-project-and-its-teams-are-open-folders.md). Extends [0023](./0023-map-of-agents.md) with [0034](./0034-areas-and-places-on-the-map.md) and [0038](./0038-a-plan-waits-as-a-draft.md).

**Decision:**
- **With a team or a goal, `:Harness map` has a map for each level:** the project among its teams, a team among its goals, a goal among its agents. Without them it is the map of agents it always was.
- **Ruvi gets every map when it opens, and then only what changed.** Moving between them asks nobody.
- **A card never moves while it exists.** The daemon's number gives its place, the nearest to the middle first. An agent of no team keeps the place it got for as long as this Ruvi runs.
- **On the project's map, a goal of several teams is next to the middle, as close to them as it can.** Its lines go to its teams only, and are the thick ones; a goal with no team hangs from the project. A place of an idle team stays reserved, so the goal may sit further from its teams. After Ruvi starts again the place is worked out anew, so it can change.
- **The card you came from is across the middle.** A goal of several teams has each one's agents on its side.
- **A goal with one task has no map.** Its card shows the agent, and `<CR>` opens the chat.
- **A review you accept whole accepts its task.** You don't say yes twice. Marking a task as done without that review asks first, since none of its code enters your files.
- **A finished goal stays until you mark it as read,** because Ruvi doesn't say when you enter a map.
- **A team with no goal leaves the map,** and comes back to the same place. A goal you did not read counts. `t` on the project's card opens `:Harness teams`, which lists every team.
- **A team's card is a folder,** so that it doesn't look like an agent's.

**Why:**
- You learn where each card is, so the map must not rearrange itself.
- The plugin has no wait between a key and the next map.

**Rejected:**
- One map with everything: it doesn't fit a screen with two goals.
- A line for each idle team: a project with many would fill the screen.
- Asking the daemon for each map when it opens: a wait at every step.
- Going away once you look: you would lose the goal before reading its agents.

**Limits:** Ruvi takes 512 cards over all the maps, and the first line says how many are left out. It needs a Ruvi whose cards say their map and place, and can be a folder.
