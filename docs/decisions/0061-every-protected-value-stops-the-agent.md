# 0061. Every protected value stops the agent

Accepted, 2026-12-27.

**Decision:** every value of a sensitive key in the worktree's `.env`, from 6 characters up, stops the agent when an outbound request carries it. Addresses, names and numbers count like passwords and keys.

**Why:** the harness can't tell from a value's shape that it is harmless. The cost is accepted: a common value can stop an agent for nothing, such as `API_URL=http://localhost:3000` once the agent reads code that names that address. A key is sensitive when its name holds a marker such as `KEY`, `API` or `AUTH`.

**Rejected:**
- Letting addresses, names and numbers through while still hiding them from the agent: fewer false stops, but a value that must not leave the machine could.
