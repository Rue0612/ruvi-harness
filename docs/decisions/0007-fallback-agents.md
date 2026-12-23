# 0007. `fallback_backends` becomes `fallback_agents`

Accepted, 2026-12-16

**Decision:**
- Same type, default (`[]`) and meaning. The old name is refused with an error that names the new one.
- Everything a user reads says "agent".
- JSON-RPC names (`backend/list`, the `backend` field) and Rust types stay.

**Why:** one word for one thing. No release has decision 0006 yet, so agent configs break only once.

**Rejected:**
- Keep the name: two words for one thing, and a second break later.
- Accept both: code for users who don't exist.
- Edit 0006: accepted decisions aren't rewritten.
- Rename the JSON-RPC too: breaks an older daemon and fixes nothing for users.
