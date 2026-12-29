# 0042. Choosing the AI model inside the harness

Accepted, 2026-12-26. Details [0003](./0003-agent-launch-and-login.md) and [0024](./0024-saved-chats.md).

**Decision:**
- **You choose inside the harness, not in `config.toml`:** one agent and model for everything, and another for any role that should differ (chats, orchestrator, team agents). `model/list` and `model/set`.
- **The choice stays in `<shared dir>/models.json` ([0081](./0081-one-service-for-each-project.md)),** with the models each agent listed when it was asked last. Nothing is read from the repository, and no sandbox sees the file.
- **A driver that never ran is started when you open the list,** only to say its models: an empty directory, no network, no harness tools and none of your files. It needs no login and no model call. If it can't, the list says why.
- **A choice counts for agents that start later.** One that works keeps its model until you change that one (`agent/model`), and its chat remembers it.
- **Another model of the same agent keeps its memory.** The session opens again with the new model, before the agent's next turn. If the provider refuses, you are told and the agent keeps the model it had.
- **Another agent can take over a chat between turns.** It works on the same files and reads the messages you saw, up to 32 KiB. It never gets the memory of the agent before it, which is deleted. If it can't start, the one before it comes back.
- **An agent that does a task of a team can't be replaced by another one,** only given another model.
- **A model's name is checked** (letters, digits and `-_.:/`, no leading `-`): agents list them, and they end up in a command line.

**Why:**
- You change models often, and a file you have to edit and reload is slow for that.
- Two agents may belong to two companies. What one kept for itself is more than the chat shows.

**Rejected:**
- A model per role in `config.toml`: Rue wants to change it at any time, without leaving the harness.
- Letting an agent choose its own model: it could choose the expensive one.

**The orchestrator's choice** is the AI of the project's chat ([0110](./0110-one-chat-for-each-project.md)).
