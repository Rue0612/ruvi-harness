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
- **What isn't the agent's fault doesn't count:** if the provider has no quota left or the test can't run, the team pauses. The agents wait with their work and go on when you say so.
- **A paused team starts no turn.** One that already runs ends first. A goal over its own token limit pauses.
- **Nobody takes over by itself** from an agent that you or a safety check stopped. You decide.
- **A task starts when those in its `after` are accepted by you,** not when their tests pass.
- **Changes you ask for in a review** go to the agent that did the work, which opens again with no tries.

**How the daemon does it:**
- **The messages:** `team/start` takes the whole text of the plan you approved. `team/pause`, `team/go_on` and `team/stop` are for the goal, and `team/accept`, `team/retry` and `team/answer` for a task. `team/read` takes a finished goal off the map. No sandbox reaches the daemon's socket, so no agent can send them.
- **The test runs on a scratch copy** of the agent's work, in Zone C, with a build directory the agent never sees. The agent has an empty file in its place.
- **`agent/list` also answers `goals`,** with their tasks. They stay on disk while they are open ([0033](./0033-a-team-on-disk.md)).

**Limits:**
- Nobody watches these turns yet, so a tool that needs your yes is refused.
- A task starts from your last commit. Accepted code that you did not commit is not in it yet (PR 12 of the design).
- The review showed the test's file empty. Since [0047](./0047-the-test-that-judged-a-task-is-in-its-review.md) it has the test.
- An agent's code runs in the same process as its test, so a hostile one can fake a pass or read the test. Your review is the last gate.

**Why:**
- You learn one map of the project, and it stays the same between goals.
- 0013 rejected fixed teams because only 28% of 127 pull requests would have stayed inside one. Here a goal crosses areas freely, so that no longer hurts.
- An agent that makes the same mistake three times rereads its own history each time. A clean start is cheaper.

**Rejected:**
- Count every failure: it closes an agent that fixes one error after another.
- Count only failures in a row: an agent that swaps between two errors never stops.
- A tool to say "done": every chat would pay for its text, and an agent can forget to call it.
- Start the next task once the test passes: code you have not accepted would reach another agent.
