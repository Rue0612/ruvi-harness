# 0023. The harness has a map of its agents

Accepted, 2026-12-24. Uses Ruvi decision 0042. [0024](./0024-saved-chats.md) also saves the first message. [0085](./0085-open-ruvis-tell-each-other.md) changes how other projects get on it.

**Decision:**
- **`:Harness map` shows every running agent of every project,** also those with their chat closed or open in another Ruvi. Ruvi draws the map and moves in it. The plugin sends projects, agents and links.
- **The daemon keeps what each agent does, in memory only:** its first message (`task`), its state and its last action (`now`). It is gone when the agent stops, and never written to disk.
- **Everything shown is real.** A question about a tool comes from the daemon. Reviews, reasons not sent and failed turns come from the chats of this Ruvi, the only one that knows them.
- **No polling:** `agent/list` with the `seen` of its last answer waits up to 30 seconds for a change. Only an open map asks.
- `<CR>` goes to the agent's chat if it is open here, and opens one if not.
- Teams join when the Collective exists ([0013](./0013-collective.md)).

**Limit:** a chat with an agent of another project shows its turns, but Ruvi reviews changes only in the project it has open.

**Rejected:**
- The plugin keeps the tasks: each Ruvi would know only its own chats.
- Saving them on disk: your messages would outlive the agent for no use yet.
- The plugin draws the map: it would rebuild moving, clicks and colors.
