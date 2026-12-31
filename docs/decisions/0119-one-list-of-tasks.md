# 0119. One list of tasks behind every view

Accepted by Rue, 2026-12-30, with the drawings of the way between the chat, the teams, the board and the timeline. This is the service's part. The screens come in a later step.

**Decision:** every piece of work is a task. The plan ([0107](./0107-the-plan-of-a-project.md)) is the one list of them, and an agent or a team works on one of its tasks.

- **The agent's chat and the team's goal keep the id of their task,** and `agent/list` and `chat/list` tell it as `planTask`. The plan still doesn't say what an agent does.
- **The goal of a team is one task.** The pieces of its agents stay inside the goal, so an agent of a team has no task of its own.
- **`agent/start` and `team/start` take a `task`,** and `roadmap/link` sets or takes away that of work that already goes on.
- **Work without a task is new.** It is only on the maps until you keep it: `roadmap/keep` puts it in the plan and links it.
- **A task that left the plan leaves its work as new.** Nothing has to be cleaned up.
- **A task can say its team,** by the id of the area ([0034](./0034-areas-and-places-on-the-map.md)). A free task then has a place on the map of its team.
- **Only you change the plan.** These calls are on Ruvi's socket, and no agent has a tool for them. An agent that ends doesn't finish its task.

**Why:**
- There were three records in one service that didn't know each other: the plan's tasks, the goals of the teams, and the chats. The same work could be on the map and missing on the board.
- With the link beside the work, it expires with the chat or the goal, as [0033](./0033-a-team-on-disk.md) and [0024](./0024-saved-chats.md) say, and needs no cleanup in the plan.

**Changes what was accepted before:**

| Before | Now |
| --- | --- |
| A task of the plan has no team (0107) | It can have one |
| A goal doesn't know the plan (0033) | It keeps the id of its task |

**Rejected:**
- The agent's id in the plan: the plan has no expiry, so it would become a record of who did what.
- Every request becomes a task of the plan by itself: its name comes from a chat that expires, and the plan would fill with small questions.
- The capsule's `task_id` ([0106](./0106-each-chat-has-a-capsule.md)) as the link: two chats can work on one task, and the notes of one would pass to the other.

**Cost:** a harness from before this can't read a plan with a team in a task, and says so. It doesn't change the file.
