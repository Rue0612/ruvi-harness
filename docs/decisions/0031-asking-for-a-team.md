# 0031. How you ask for a team

Accepted, 2026-12-26. Builds decision 6 of [0013](./0013-collective.md), on the plan format of [0030](./0030-team-plan-format.md).

**Decision:**
- **An agent can propose a team in any chat,** in Plan or in Build, when you ask or when the goal splits well. It does so with the `propose_team` tool. Its description is short; the format comes only when the agent calls it with no plan.
- **The harness checks the plan** and answers with every problem. If one agent is enough, it asks you on a card in the chat (`agent/team`). The numbers on the card are counted by the harness, and its only text from the agent is the goal, with invisible characters shown.
- **"One agent, start now":** in Plan, the chat goes to Build and the same agent starts the work with its plan. In Build it goes on in the same turn.
- **Closing the card, or no answer in five minutes, starts nothing.**
- **`teams`** in the config turns all of this on. It is off until a chat can start a team: until then a plan that fits a team, or your choice of a team, only says so.
- Nothing about the plan is saved, except the card in the saved chat.

**Why:** a plan for a team is still a plan, so there is nothing new to learn. The check costs no tokens. Writing the plan does, but one agent uses it too.

**Rejected:**
- A `:Harness team` command: one more to remember.
- The whole format in the tool's description: every chat would pay for it.
- A Team mode after Build and Plan. The mode says what an agent may do. A team is a place for goals and agents, so it can be used with either mode, even with one agent. That is why the card says "Several agents", not "Team".
