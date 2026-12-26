# 0032. Teams are permanent areas, and what makes an agent stuck

Accepted, 2026-12-26. Replaces item 2 of [0013](./0013-collective.md), "Teams are formed for each goal". Details items 3 and 4.

**Decision:**
- **A team is a permanent area of a project,** such as Interface or Language server. An idle one runs nothing and costs nothing.
- **Agents are born for each goal,** one per task, and close when it is done.
- **A goal links to every team it needs,** with agents in each. A goal of one team stays inside it.
- **Who defines the teams:** the harness suggests them from the code, with no model; you write them; or a model suggests or changes them. Nothing counts before your yes. They are kept on your computer, never read from the repository.
- **A try** is the agent ending its turn and the harness's run of the task's test failing. What the agent runs by itself doesn't count. The agent gets the test's name and the error, never its code.
- **Three failures of the same kind close the agent,** also with others in between. The same kind means the same error; the line may move.
- **A different error each time doesn't close it.** Its token or cost limit does.
- **A task gets two agents,** each starting clean. Then you decide, and each yes gives it one more.
- **What isn't the agent's fault doesn't count:** if the provider has no quota left or the test can't run, the team pauses. The agent waits with its work and goes on when you say so.
- **Nobody takes over by itself** from an agent that you or a safety check stopped. You decide.
- **A task starts when those in its `after` are accepted by you,** not when their tests pass.
- **Changes you ask for in a review** go to the agent that did the work, which opens again with no tries.

**Why:**
- You learn one map of the project, and it stays the same between goals.
- 0013 rejected fixed teams because only 28% of 127 pull requests would have stayed inside one. Here a goal crosses areas freely, so that no longer hurts.
- An agent that makes the same mistake three times rereads its own history each time. A clean start is cheaper.

**Rejected:**
- Count every failure: it closes an agent that fixes one error after another.
- Count only failures in a row: an agent that swaps between two errors never stops.
- A tool to say "done": every chat would pay for its text, and an agent can forget to call it.
- Start the next task once the test passes: code you have not accepted would reach another agent.
