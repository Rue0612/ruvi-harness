# 0144. The open projects are folders of one map

Accepted, 2027-01-01. Rue chose both layouts with an option, and what the Ruvis tell each other ([0143](./0143-open-ruvis-tell-their-teams.md)). Changes [0136](./0136-the-project-and-its-teams-are-open-folders.md), where other projects were closed cards around this one. Needs Ruvi's [0145](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0145-open-folders-stay-side-by-side.md).

**Decision:**
- **Each project with a Ruvi open is an open folder,** and Ruvi keeps them on the screen together (`mapFolders`). One shows its cards, the others are closed. Where they stand is Ruvi's option: `map_folders_layout`, `"tabs"` or `"side"`.
- **This Ruvi's project comes first** and the tab opens in it, the others by name. It is drawn the same with and without them, so nothing moves when another Ruvi opens or closes.
- **Closed, a folder says** how many teams it has, or agents when it has no team, and how many things in it need you, or that someone works.
- **Another project shows as in its own Ruvi:** its busy teams, each goal as a line over its agents, and the plans that need a yes. Something that waits and has no agent, such as a task whose agents gave up, has a card too: all that a folder counts can be found in it.
- **It only shows.** Its cards have no key for a new agent, a model, a limit, a pause or a stop, and its goals have no chat. `<CR>` on what waits says in which Ruvi to answer.
- **The board and the timeline are of this Ruvi's project only.** The plan of another is never told.
- **A project that closes** leaves the map at once, and a message says so: you may have been in it.
- **When there are too many cards,** this project comes first, then the folder of each other one, then what is in them.

**Why:** the map of 0136 showed no team of any project while another was open. Here one project has the screen, and the others still say what they need.

**Rejected:**
- A closed card for each project besides its folder: two cards to keep the same, and the user's own project would move to another map when a second Ruvi opens.
- Answering from here: it could approve a command in another project (0085).

**Limits:**
- A goal of two teams counts in both for what needs you, as in its own Ruvi.
- A team that works on two projects has no folder of its own yet ([0153](./0153-a-team-of-two-projects.md)).
