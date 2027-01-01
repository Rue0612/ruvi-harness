# 0085. The open Ruvis tell each other what their agents do

Accepted, 2026-12-27. Rue approved the look and the way. Changes [0023](./0023-map-of-agents.md) and [0053](./0053-the-plugin-starts-with-ruvi.md), since each service knows only its own project ([0081](./0081-one-service-for-each-project.md)). [0143](./0143-open-ruvis-tell-their-teams.md) adds its teams and goals to what each tells.

**Decision:**
- **The map has a card for each project with a Ruvi open,** with its agents. The pending list and its count have those of the other projects too, also with `teams` off. So does the start screen's count of agents, when it opens.
- **Each Ruvi's plugin tells the others,** over a Unix socket in `windows/` of the plugin's data: its project, its agents with what 0023 keeps of them, and what waits there for the user, chats included. Every message replaces the one before.
- **Only in memory.** On the disk there are empty lock files and sockets. A Ruvi that closes, or is killed, leaves the map at once, also while agents finish there.
- **The socket only tells.** Nothing on it asks for something, so no Ruvi can act in the project of another. `<CR>` on such an agent, on the map or in the list, says in which Ruvi to answer. Its card has no key for the model, the limits or a new agent.
- **A Ruvi speaks only for the project it opened,** whatever its service says, and for that project no other service counts.
- **What comes in is not trusted:** the directory is `0700` and each socket `0600`, so the system lets in only the same user. A message is 512 KiB at most, and one with a field, a version or a kind that isn't known is refused. There are at most 64 agents and 64 things that wait, those that wait first. An agent's id must be one that the harness gives, and control, invisible and reordering characters are taken out.
- **No service hears any of it.** A service's sandbox has only its project's folder and the shared one, and the plugin never passes on what it heard.
- **Nobody waits for another.** Each connection has its own threads. A slow Ruvi gets only the newest message, and one that doesn't read for 2 seconds is dropped and tried again. One that this Ruvi goes to is told nothing before it says something, so a stopped one doesn't collect messages.
- **32 Ruvis at most.** Each takes the first of 32 places by its lock. Who holds the lock may remove the socket a killed one left there. The 33rd works, with only its own project on the map.
- **Two Ruvis in one project** count each agent once in the others. An agent waits there when one of them says so. The two don't show each other's reviews, as before.

**Changes in older decisions:** the plugin now follows its service in every window from the start, not only with a map open or `teams` on. It is still one call that waits for a change, and it never starts a service. The plugin keeps `listen-local`, for this alone.

**Rejected:**
- A check of the user on each connection (`SO_PEERCRED`), as the daemon has: every plugin is in its own process namespace, where the kernel shows the other end as process 0, and `rustix` can't take that. It would need two more crates, and the directory already keeps others out. Rue chose this. The check can come back without new crates once Rust's own `peer_cred` is stable. Nobody can ask for anything here, as they can with the daemon.
- A file for each project with what its agents do: it would be on the disk, which 0023 rules out.
- Through Ruvi's service: a new message in Ruvi for one plugin.
- A window that asks the services of other projects: then one window's plugin could act in all of them.
- Answering from any window: it could approve a command in another project.

**Limits:**
- Every program that can write in the plugin's data as your user can also say something false here. It is only shown: it approves nothing.
- A Ruvi you suspended with `Ctrl-Z` stays on the map as it was, until it has too much to read.
- During an update, Ruvis with different versions of the plugin may not show each other until all are opened again.
- Two projects whose folders have the same name look the same in the message.
- The map still has the agents that this Ruvi's own service names in a project with no Ruvi open. A service in its sandbox knows only its own project.
