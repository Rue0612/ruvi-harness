# 0060. A sign-in that ended asks in the chat

Accepted, 2026-12-26. Extends decision 0058.

**Decision:**
- A driver answers `driver/prompt` with error `-32002` when the provider takes no login the agent has. For a login that the harness keeps, the daemon passes it on as "not signed in".
- The chat then shows one card, with "Sign in again" and "Not now". Signing in from any window or chat ends every card for that agent.
- After the sign-in the same message goes out by itself. An agent that had already started to answer is told "Go on where you stopped." instead, so it doesn't do its work twice.
- "Not now" gives the message back to the box, with those that waited for the turn.
- A team pauses instead of losing the task.

**Why:** a login can end in the middle of the work. The user should neither look for the cause nor write the message again.

**Rejected:**
- Asking the provider's program for its status before each turn: it can still say "signed in" when the login can't be renewed.
- Finding the reason in the text of the answer: it changes between versions, and an agent could write it.
- Restarting the agent after the sign-in: it reads the kept login on each turn, so its session goes on.
