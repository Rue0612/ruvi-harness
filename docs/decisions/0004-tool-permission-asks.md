# 0004. Tool permissions are asked in Ruvi's dialog, one at a time

Accepted, 2026-12-15. [0019](./0019-questions-carry-the-whole-call.md) replaces the cut `input`.

**Decision:**
- With `confirm: true`, `agent/prompt` sends `agent/confirm { id, backend, tool, summary, input, timeoutSecs }` back on the same connection. `tool` and `summary` are cut to 200 characters, `input` to 1500.
- Only `{"allow": true}` allows, once. Plan mode, no `confirm`, an error, a closed connection or no answer in `permission_timeout_secs` (300) denies.
- The plugin shows `ui/confirm`: Deny (also when you close it) or Allow once. Without the `ui` permission, tools are denied.
- A driver gets `allow` or `deny`. An ACP agent gets `allow_once` or `reject_once`, or `cancelled` if that option is missing. Never `allow_always`.
- Each answer goes to the daemon's stderr. Waiting counts in `turn_timeout_secs`. A late answer does nothing.

**Why:** you decide each command where you already are, and silence, a crash or a lost connection leave the tool unrun. It needs no new socket.

**Rejected:**
- An allowlist in the config: easy to get wrong without noticing. Can come later.
- "Allow always": one click would grant a power you can't see or take back.
- Deny everything: agents couldn't build or test.
