# 0038. A proposed plan waits as a draft, and your yes names its text

Accepted, 2026-12-26. Follows [0031](./0031-asking-for-a-team.md) and [0032](./0032-permanent-teams-and-stuck-agents.md).

**Decision:**
- **A plan that an agent proposes becomes a draft on the map.** `agent/list` tells it as one more goal, in the state `draft`, with the same places it keeps once it runs.
- **`team/plan` reads it, `team/approve` starts it and `team/refuse` drops it.** The answers name the hash of the text you read. If the plan changed meanwhile, nothing happens and you read it again.
- **`team/change` puts your own text in its place, and `team/undo` goes back to the one before,** once. They name the hash too. A text with problems changes nothing, and the answer says the line of each one.
- **Only you can answer.** These go through the daemon's socket, which no sandbox has.
- **Drafts are kept apart from the goals that run,** so the code that opens agents never sees one.
- **An agent can send the next text of its own draft** (`draft` in `propose_team`). Tasks that stay keep their place, those with another content are marked `changed`, and those that went say which task has their code now.
- **Each page of the plan has its own hash,** so a screen knows what you read and what you have to read again.
- **An agent has at most 5 drafts waiting,** and one that works on a task of a team can't propose.
- **A draft is on disk like a team** ([0033](./0033-a-team-on-disk.md)): in `<data dir>/team-drafts/`, until you answer or after `saved_chats_days` without a change.

**Why:**
- An agent can write while you read. Without the hash, your yes could start a text you never saw.
- The places tell you where each agent will be before it exists.

**Rejected:**
- A draft as a paused goal: one forgotten check, and `team/go_on` would start it with no yes.
- The yes in the chat's card: a plan is too long to read there.
- One draft for each agent: a second plan from the same chat would replace the first without asking.
