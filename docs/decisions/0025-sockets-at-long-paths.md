# 0025. Sockets work at paths of any length

Accepted, 2026-12-25

**Decision:** a socket stays in its own directory, however long the path is.
- **On Linux,** the kernel takes 107 bytes of path. A longer one is reached through its directory, opened first without following a link, as `/proc/self/fd/<number>/<name>`. It covers `daemon.sock` and each agent's proxy and MCP sockets.
- **In the sandbox,** the proxy's directory is mounted read-only at a short fixed path, as the MCP one already was. The agent no longer sees where it is outside, and can't change it.
- **On macOS** there is no such way in. A path over 103 bytes gives an error that names it, before anything is made.

**Why:** the path holds the home and the project's name, so a folder with 13 letters could keep an agent from starting. This way nothing moves: the private `0700` directories, the user check and the chats on disk stay as they were, and nobody can swap the directory between the check and the use.

**Rejected:**
- `XDG_RUNTIME_DIR`: short, but some systems don't set it. Then only the shared `/tmp` is left, where others can take a name first.
- Short directories inside the data directory: a long home still fails.
- Sockets without a file (abstract): they have no permissions.
- Changing the working directory: it changes for every thread of the daemon.

**Cost:** a long path needs `/proc`, which the sandbox needs anyway.
