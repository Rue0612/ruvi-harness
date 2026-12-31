# 0129. The project's decisions beside its plan

Accepted, 2026-12-31. Rue approved the timeline with a `Decisions` folder on 2026-12-30. This is the service's part. The screens are in [0134](./0134-a-folder-for-each-version.md).

**Decision:**
- **A task can have an `adr`:** the number of the decision it follows, as in the name of its file (`adr = "0107"`). An import from `TASKS.md` ([0111](./0111-tasks-from-a-markdown-list.md)) takes the first decision that an item links to by its path in the project.
- **`roadmap/decisions` lists the project's decisions,** the newest first. Each has its number, its title and the path of its file. The title is the first heading, or comes from the file's name when there is none.
- **The decisions are in `docs/decisions`,** and the name of each begins with its number, as in `0107-the-plan-of-a-project.md`. Other files there are not in the list.
- **A number that no file has is not an error.** The decision can be on a branch that isn't merged.

**What is read:**
- The names in `docs/decisions` of your own copy of the project, not of an agent's worktree, and the first 1 KiB of each decision, for its title.
- Only when Ruvi asks for the list. `roadmap/read` still reads nothing from the repository.
- Only Ruvi can ask, on its own socket. No agent has a tool for it, and no model gets it.

**What is kept:** nothing, neither on disk nor in memory. An import that you accept writes the numbers in your plan.

**Safety:** whoever can write to the repository chooses these names and titles.
- No link is followed, neither to the directory nor to a file, so the list can't show a file from outside the project. A pipe or a device is left out and never waited for.
- A name has only letters, digits, `-`, `_` and `.`. Hidden characters in a title are written out, and a title has at most 200 characters.
- An answer has the 500 newest decisions, and says how many more there are. A directory with more than 10,000 names is refused.

**Rejected:**
- The list in the answer of `roadmap/read`: the board and the map would read the repository for nothing.
- The path of the file on the task: a decision that gets a new title would lose its task.
- Finding a task's decision by its name: a guess can link the wrong one.
- A setting for the directory: no project needs another one yet.

**Cost:**
- Two decisions can have the same number, and then a task with it belongs to both.
- A task that is already in the plan doesn't get its decision from a second import, since an import never changes what is there.
- A harness from before this can't read a plan with an `adr`, and says so. It doesn't change the file.
