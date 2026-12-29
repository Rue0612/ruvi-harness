# 0028. A driver fixes files in the agent's home

Accepted, 2026-12-26. Decision 0083 removes `home_files`.

**Decision:** a driver's `ruvi-sidecar.toml` can list `home_fixed = [{ target, text }]` in `[driver]`. The daemon writes each file in the agent's private home, which is read-only ([0016](./0016-read-only-agent-home.md)), before the agent starts.
- `{driver}` in a text is the path of the driver's executable, for settings that name a program to run. A path with a quote, a backslash or a control character is refused.
- Your config can't set `home_fixed`, and a `home_files` or `home_writable` entry that overlaps one stops the start. [0093](./0093-a-fixed-file-in-a-writable-directory.md) lets a fixed file be right inside a `home_writable` directory.
- A driver you build yourself (`command`) has no `[driver]` table. Give it the same files with `home_files`.

**Why:** some agents have a terminal and web tools of their own, and only a settings file turns them off. The driver knows what the file must say, and each agent gets the same one with nothing for you to write by hand. Your own settings of that agent aren't read or changed.

**Rejected:**
- You write the files: a mistake would leave the agent's own tools on.
- The driver writes them: it runs in the sandbox with the agent, so the agent could write them too.
- The daemon runs the driver to get the text: a driver would run outside the sandbox.
- Allow read-only files inside a writable directory: not needed while the agent keeps its conversations in a directory of their own.
