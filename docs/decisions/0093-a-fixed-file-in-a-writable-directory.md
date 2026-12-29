# 0093. A fixed file may sit in a writable directory

Accepted, 2026-12-28.

**Decision:** a `home_fixed` file may be right inside a `home_writable` directory. The daemon mounts it read-only over that directory, so the agent writes around it and can't change, delete or replace it.
- Only right inside it. Deeper down, the agent could move a directory between the two and write its own file at that path.
- The login file still can't be in a writable directory.
- The directory is kept between agents. Before each one, the daemon puts a file where the fixed one goes, in place of a link or a directory left there.

**Why:** some agents keep their settings in the directory where they must write, and don't start when it is read-only. This replaces the last rejected option of [0028](./0028-files-the-driver-fixes.md).

**Rejected:**
- Make only the subdirectories writable: the agent creates files beside its settings and fails.
- Let the settings be writable too: the agent could turn its own tools back on.

**Cost:** what the agent writes beside the fixed file stays for its next run, so a driver lists such a directory only when the agent reads nothing there that decides what it may do, other than the fixed files.
