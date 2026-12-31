# 0115. The code map shows what changed

Accepted, 2026-12-30. The look and the folders are accepted (Rue).

**Decision:** `:harness code-map` shows the parts of a program and who uses whom, and marks those that changed since the user last looked.

- **A part is what the code already names:** a file or a directory at the top of a program's `src/`. Files that share the first word of their name are one part. A link that isn't sure is never shown ([0108](./0108-a-common-name-proves-no-link.md), [0109](./0109-links-through-use-and-types.md)).
- **Ruvi draws it in two ways** (Ruvi decision 0121). By module: folders, then the parts in one, then one part with those around it. From above: every part, with the lines of one.
- **A card is a name,** and a dot when the part changed. The rest is beside the one part the user opens: the first sentence of its own `//!` comment, and what changed, in the titles of the commits. No model writes on it.
- **The first folders come from the code,** as the teams do: links, and files that change together.
- **`o` makes others.** By what works together, from the code. By what each part does, or as the user says, by an agent. The folders are a suggestion on the map until `y`, and `u` goes back.
- **The agent can't change what is true.** It gives names, and which part goes where. An answer that leaves a part out, has one twice or makes one up is refused, and it gets one more try. It runs only when the user asks, in the sandbox of the project's chat, which only reads, and without the project's notes. It has no chat, is on no list, and everything of it is deleted after the answer.
- **Folders and places are kept,** in one file for each project in the harness's data: names of parts, with a folder, a column and a row. A new part joins the folder it is most linked to. The file says nothing about when the user looked.
- **One commit per project is saved,** the one the user saw last, when the map closes. With it goes the time, to know when it is too old. The next look replaces both. They are deleted after `code_map_days` (30), also when the map isn't opened again, by the project's daemon: it looks when it starts and every hour. `0` saves no commit, and nothing is marked as changed.

**Why:** a map of everything is looked at once and forgotten. What changed is a reason to open it again. And a part is easier to find under a name the user would give it than under the one the files have.

**Rejected:**
- A C4 diagram: its boxes are drawn by hand, so it goes out of date.
- Folders written by the user in `config.toml`: work before the map is of any use.
- Folders only from an agent: they would cost tokens before the first look.
- An agent's folders used at once: the user would lose the ones they know.
- A description written by a model: it costs tokens, and may be wrong about the code.
- Rows by what a part does, such as "changes files": 34 of 53 were right.
- Saving when the user looked, or every commit seen: a history of the user, which the map doesn't need.

**Limits:** only Rust, and only what is committed. When a project is never opened again, no daemon runs for it, so its saved commit stays, as its chats do. A program with one or two files at the top of `src/` shows as one or two parts. One that had few parts at its first look has no folders, and gets none by itself when it grows: `o` makes them. An agent's folders are only as good as the agent: the check can't tell a poor grouping from a good one.
