# 0097. You choose what you are told of

Accepted, 2026-12-29. Follows [0049](./0049-a-team-waits-for-your-yes.md) and [0057](./0057-spending-limits-are-changed-in-the-harness.md).

**Decision:**
- **One message in Ruvi says what just happened to the teams of the project:** an agent needs you, a plan waits for your yes, a goal is done, or a test keeps failing.
- **You choose which ones inside the harness,** in `Notifications` of the start screen's menu (`o`). All start on. The line and its window only exist with `teams`.
- **A failing test is told after a number of tries,** 3 at first. It counts each run of the task's test that failed, with all its agents, and starts again when you send an agent to it. `notify_after_tries` in `config.toml` has the numbers to pick from.
- **Each thing is told once,** and only by the Ruvi with that project open. What already waited when Ruvi started is not told: the pending count shows it.
- **Off only takes away the message.** What needs you stays in the pending list.
- **An open chat shows what its own agent wants,** so there is no message for that.
- **The daemon keeps the choices** in `<shared dir>/notices.json`, for all projects. Only its socket takes them, so no agent can turn a message off.

**Why:**
- Nobody watches a team all the time, and a count that goes from 1 to 2 is easy to miss.
- No model takes part, so it costs no tokens.

**Rejected:**
- On and off in `config.toml`: it is changed often, like a limit.
- The tries of one agent: it closes at the third failure of a kind, and its count goes with it.
- A system notification: it leaves Ruvi, and needs one more permission.

**Not built yet:** "Two agents change the same code", which comes with the form that settles it.
