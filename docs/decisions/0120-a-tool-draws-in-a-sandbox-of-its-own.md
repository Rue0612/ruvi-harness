# 0120. A tool draws in a sandbox of its own

Accepted, 2026-12-30. Adds to [0114](./0114-tools-you-add-speak-mcp.md). Needs Ruvi decision 0113 (`terminal-look`).

**Decision:** a tool with the right `picture` can answer with a picture that looks like the user's own terminal.
- **It says what to draw** in its answer, as a text. The harness starts the tool's own program again, with `--picture`, and passes on the PNG it writes.
- **In a sandbox for that one picture:** the system's files and programs, the settings and fonts of the user's terminal to read, a `/tmp` of its own, terminals, and sockets in that `/tmp`. No project, nothing the agent built, no network, no key or login.
- **Nothing stays:** the sandbox ends with the picture, and its folder is deleted.
- **The look is the user's choice:** without `terminal-look` in `[plugin.ruvi-harness.service]` the harness works as before. A picture then has a standard look, and its text says so.
- **A picture that fails** leaves the answer's text, with the reason.

**Why:** Rue wants agents to see 1:1 what the user would see (2026-12-30), so the picture comes from the real terminal program on a hidden display. That needs files of the home folder, which the project's code must not read. The project's code must not change the picture either.

**Limits:**
- What to draw comes from where the project runs, so a hostile project can have anything drawn. It gets nothing back, and the tool must read the text with care.
- Only programs in the system's folders run there, not one in `~/.cargo/bin`.
- It takes none of the `max_global_commands`: the tool that asks holds one, and could wait for itself.

**Rejected:**
- Draw where the tool runs: the project's code would read the user's settings and could change the picture.
- Draw with a font of our own: it isn't what the user sees (Rue).
- A print of the user's desktop: it shows what else is open, and needs control over the desktop.
- Keep the display open between pictures: over 100 MB of memory to save about a quarter of a second.
