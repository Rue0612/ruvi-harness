# 0033. A team stays on disk only while its goal is open

Accepted, 2026-12-26. Details [0032](./0032-permanent-teams-and-stuck-agents.md).

**Decision:**
- **Each open goal has one file,** `<data dir>/teams/<goal id>.json`: the plan you approved, with the code of its tests, and who did what. It holds no code that an agent wrote.
- **It is deleted when you read the finished goal or stop it.** An idle one goes after `saved_chats_days` (30) without a change, damaged or not. `0` writes nothing.
- **Only you can read it** (`0600`, in a `0700` directory), and no sandbox sees it.
- **After the daemon starts again, a team that would go on by itself is paused,** except right after a retire ([0074](./0074-one-daemon-that-ends-cleanly.md)). Once you go on, each agent opens again with its memory and continues its task. One that can't come back gives its task to a new agent, which doesn't count as one more.
- **A saved plan is checked again when it is read.** One that is damaged stays out.

**Why:**
- Without it, restarting the computer loses the plan and who was stuck.
- Agents cost tokens, and nobody may be there when the daemon starts.

**Rejected:**
- Keep it 30 days after the goal ends: one more record of what you did, with no use for it yet.
- Never write it: every restart would start the team over.
- Its own option for the days: a team needs its agents' chats to go on, so both have to last as long.
