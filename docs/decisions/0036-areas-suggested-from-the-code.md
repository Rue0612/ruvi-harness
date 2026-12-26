# 0036. Areas suggested from the code

Accepted, 2026-12-26. Details [0032](./0032-permanent-teams-and-stuck-agents.md) and [0034](./0034-areas-and-places-on-the-map.md).

**Decision:**
- **`team/suggest_areas` answers areas with a name and paths,** with no model and no tokens. It changes nothing: they count only when you send them with `team/set_areas`.
- **It reads the last commit and up to 1000 before it,** through the confined git reader and parser. Your unsaved work is not in it.
- **Three signs tie two Rust files,** with the same weight in total: one uses the other, the same commit changes both, or they share a directory or the first word of their name. A file and its unit tests count as one.
- **Files with strong ties make an area** (the Louvain method). The same commit always gives the same areas.
- **Busy files tie nothing:** those that more than 1 in 8 commits change. They come apart, in `busy`. A commit that changes more than 30 modules ties nothing either.
- **An area gets whole directories** where most files are its own, and the single files that are elsewhere. Integration tests, docs and other files go with their directory.
- **Its name is the word** that most of its paths have and other areas don't, or a number when they share none. You can change it.

**Why:**
- Uses alone put everything around the shared types. The history alone knows nothing of new files. Directories alone miss an area that crosses crates, such as a feature with its drawing and its logic.
- On Ruvi it suggests 11 areas and on this repository 9, in about 20 ms after the code is indexed.

**Limits:**
- Rust only, like the map. A project with no Rust gets no suggestion.
- A shallow clone lacks its history, so only the other two signs count.
- A renamed file loses the history of its old name.

**Rejected:**
- Asking a model: it costs tokens for something the code already says. A model may still suggest changes later.
- One area for each directory or crate: large crates hold several areas.
- Letting you set the number of areas: you can join and split them.
