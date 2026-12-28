# 0086. File modes guard the agents' sockets

Accepted, 2026-12-27.

**Decision:** the daemon has two sockets for each agent, for the proxy and for its tools. Each is a `0600` file in a `0700` directory, and the daemon no longer asks `SO_PEERCRED` who connected. Ruvi still asks it of every client it lets in to the daemon ([0082](./0082-ruvi-lets-the-clients-in.md)).

**Why:** the daemon runs in a sandbox of its own. For a program of another sandbox the kernel gives the right user and process number 0. `rustix`, the crate that reads them, takes 0 for an error, so the daemon refused every agent. The check added nothing: to connect, the kernel already asks for write permission on the socket's file, which only this user has. Root can do it, and could before too.

What keeps one agent from the sockets of another is the sandbox, since all agents run as the same user: each sees only its own two. A test in real sandboxes checks both.

**Rejected:**
- Take that error for a yes: it depends on how `rustix` fails.
- Another crate, or `unsafe`, for a check that adds nothing.
