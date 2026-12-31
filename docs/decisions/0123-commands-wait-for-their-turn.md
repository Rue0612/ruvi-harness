# 0123. Commands wait for their turn

Accepted by Rue, 2026-12-30. Changes a detail of [0114](./0114-tools-you-add-speak-mcp.md): an added tool counts apart.

**Decision:**
- **A command that finds no free place waits** instead of being refused. The first to come goes first, in all projects.
- **The tests of a review and of a team's task go before the agents:** they count as if they had come 5 minutes earlier. An agent that came before that still goes first, so nobody waits forever.
- **There are three kinds of places,** each with its own line:
  - `max_global_commands`: what may build, test or run long (`cargo` and the commands you allow).
  - `max_global_small_commands`: `git`, and reading, searching and editing files. They take milliseconds, so a build never holds them back.
  - Added tools that are open: as many as `max_global_commands`, counted apart. They don't wait.
- **Who is stopped leaves the line:** the agent, the turn that called the command, or the review.
- **You see it.** The map says `in line: cargo test`, and the chat that it waits for its turn.
- **The agent hears it.** Its answer says how long the command waited. After 10 minutes in the line it hears so, and calls again to go on waiting. Its turn in the line is kept for 10 more.
- **The time in the line counts in no time limit,** neither the command's nor the turn's. While another command of the same agent runs, the turn's time goes on, so an agent can't stop its own time limit with commands that wait for each other. So a review no longer says that a check hit its time limit when it only found no place.

**Why:** the fifth command at once was refused. The agent then spent a turn to try again, and a review took the refusal for a check that ran out of time. With many agents that happens all the time.

**How:** whoever waits holds a locked file in the folder that the services of all projects share, named by when it came. A place goes to someone only if enough are left for those who came earlier. The system gives the lock back when a service dies, so a ticket never outlives it. In each service only as many look for a place as could get one; the rest sleep. A place that another project gives back is seen within a quarter of a second.

**Rejected:**
- One line for everything: reading a file would wait for minutes behind builds.
- An added tool that waits: it stays open while its agent runs other commands. Two agents could each hold what the other waits for.
- Reviews always first, with no limit: many reviews would hold the agents back forever.
- More builds at once by default: each uses all the processors and up to several GB of memory.

**Limits:**
- While one command of an agent waits, the time limit of its turn stands still, also when it does something else meanwhile.
- A command whose caller is gone stays in the line and runs, until the agent or its turn ends. That happens when an agent's own time limit for a tool call ends first.
- The order goes by the computer's clock. When that is set back, whoever comes then goes before those who wait.
