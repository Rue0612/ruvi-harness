# 0073. Each command has an empty cache

Accepted, 2026-12-27. [0088](./0088-a-command-has-its-own-tmp.md) shows that temporary directory at `/tmp`, and never gives a number to two commands.

**Decision:** in Zone C, where an agent's commands run, `XDG_CACHE_HOME` is an empty directory inside the temporary directory that each command already has. It goes with the rest when the command ends.

A command can write to nothing that it could not write to before, and no limit changes. Your own cache stays out of reach. A cache left by a daemon that died mid-command is removed before the next command gets that number.

**Why:** programs that keep a cache failed, because they can't write to the home. In Ruvi about 33 tests did, with nothing wrong in them.

**Rejected:**
- Let commands write to your `~/.cache`: they could change what your own programs read later.
- One cache kept for each agent: a command could leave something there for the next one, and it takes disk.
- Change `HOME`: Cargo and rustup look for their files there.

**Limit:** programs that ignore `XDG_CACHE_HOME` still fail.
