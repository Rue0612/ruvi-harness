# 0139. The project's chat plans teams, and hears when one gives up

Accepted by Rue, 2026-12-29, as the fifth of the seven steps of [0110](./0110-one-chat-for-each-project.md).

**Decision:** with `teams` on, the AI of the project's chat can propose a plan for a team, and runs once by itself when the agents of that plan give up on a task.

- **It proposes, you decide.** `propose_team` leaves the plan as a draft, as any other agent's ([0038](./0038-a-plan-waits-as-a-draft.md)). Nothing starts before your yes to that exact text.
- **The plan is one line under the answer,** as an agent is ([0117](./0117-the-projects-chat-opens-agents.md)). It says how the work goes. `<CR>` opens what waits for you: the pages of the draft, the stuck task, or the chat that asks. With nothing to answer it goes to the goal's card, as `m` does.
- **One agent is still a choice.** The chat writes no code, so its AI opens one agent for all of the plan. That agent gets your message, or the tasks of the plan you said yes to.
- **It hears once of each task that got stuck.** The AI gets the task, and why the last agent gave up, with what its test said, quoted as data. The chat says in a notice why it answers although you wrote nothing.
- **It can only propose another text for that task.** The change waits for your yes, in the question about the stuck task, where you can read it first. Everything else in the plan stays, as when you change it yourself ([0098](./0098-what-you-decide-about-a-stuck-task.md)).
- **Your yes puts the text in the plan and starts a new agent for that task.** It names the text you saw. If the plan changed meanwhile, the yes is refused.
- **An answer to no message opens no agent and proposes no other plan.** You asked for nothing new.

**It wakes only when another text could help:** the test kept failing the same way, a limit was reached, or the agent asked for help or refused the work it builds on. Not when you stopped the agent, when it just ended, or when its work was not safe to test.

**Changes what was accepted before:**

| Before | Now |
| --- | --- |
| The AI of the project's chat runs only when you write ([0110](./0110-one-chat-for-each-project.md)) | It also runs once for each task that its own plan got stuck on |
| Only you change the text of a task that runs ([0098](./0098-what-you-decide-about-a-stuck-task.md)) | The AI that planned it can propose a text. Only you put it in the plan |

**Why:** two agents that fail in the same way often have a wrong task. Whoever wrote it knows best what it meant, and you come back to a question with an answer ready.

**Rejected:**
- Let the AI start the new agent: a wrong plan would then spend tokens in circles.
- Tell it of every end of a task: each costs tokens, and most need nothing.
- Keep an AI awake while the team works: the daemon follows the work, at no tokens.
- Let it rewrite the whole plan: the other agents already have the old one.

**Limits:**
- It is told once of a task, also after your yes. When the new text fails too, only you decide.
- It hears nothing when you deleted the chat, when `teams` is off or when the spending limits are reached. The question about the task is there anyway.
- A plan of another agent wakes nobody.
