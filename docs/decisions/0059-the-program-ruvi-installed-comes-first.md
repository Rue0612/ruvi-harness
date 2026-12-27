# 0059. A driver runs the program that Ruvi installed

Accepted, 2026-12-26. Follows Ruvi's decision 0058.

**Decision:**
- When Ruvi installed the program that a driver runs, such as Claude Code, the agents, the sign-in and the list of models use that copy. It comes first in the sandbox's `$PATH`.
- It is always the newest that its maker signed. Ruvi downloads and checks it; the harness only finds it.
- `download = false` in the agent's table leaves the program to the user, in a directory of `PATH` ([0085](./0085-ruvi-makes-every-sandbox.md)). A driver built by hand (`command`) never uses Ruvi's copy.

**Why:** a user needs no install step before the first agent, and another copy on the computer can't take its place.

**Rejected:**
- The daemon downloading it: a second downloader, with network access.
- Using the user's copy when there is one: which version runs would depend on the computer.
