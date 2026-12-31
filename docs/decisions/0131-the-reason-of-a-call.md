# 0131. A call that needs your yes comes with the agent's reason

Accepted by Rue, 2026-12-30, with the drawings of the screen that shows everything that waits for you. This is its first part, in the daemon: no screen shows the reason yet. Adds a field to the question of [0004](./0004-tool-permission-asks.md) and a line to what a conversation starts with ([0090](./0090-every-conversation-starts-with-the-rules.md)).

**Decision:**
- **The reason is what the agent wrote between its last tool call and this one.** Nothing older counts, and nothing of another turn. When it wrote nothing there, the reason is empty, and the screen says so.
- **It is on one line, with hidden characters visible, and has 300 characters at most.** A longer text loses its start, with `…` in its place: what is nearest to the call says most about it.
- **`agent/confirm` sends it as `reason`,** a field of its own. The whole request stays in `tool`, `summary` and `input`, and a request too long to show is still refused.
- **It is kept with a call that waits:** of a team ([0049](./0049-a-team-waits-for-your-yes.md)), of an agent that the project's chat opened ([0118](./0118-an-opened-agent-waits-for-your-yes.md)), and for a new name in a contract ([0051](./0051-a-new-name-asks-you.md)). It goes with the call.
- **It never changes what a yes is for.** The hash of your answer covers the reason that you read. But the same call with other words before it is the same call: it isn't asked twice, and a yes to it still runs it once.
- **Every conversation starts with one line that asks for it:** one sentence right before a call that may need your yes.

**Why:** a command alone says what runs, not what for. To find out you had to open the chat and read up.

**It is only the agent's word.** Nothing checks it, and a hostile agent can lie in it. So it has to be shown as a quote with the agent's name, and it goes before the request does when there is no room for both.

**Limits:**
- An agent that runs several calls at once gives a reason to the one its text came before. The others have none.
- A driver that shows a call again before it asks, as ACP agents may, can lose the reason. It is then empty, never that of another call.
- A request for a command ([0102](./0102-an-agent-asks-for-a-command.md)) has its `why` already, and a question about an allowed command that changed ([0112](./0112-you-see-and-remove-what-you-allowed.md)) comes from the harness. Neither has this field.

**Rejected:**
- The last text of the turn, however old: it would explain another call.
- A field that the agent fills in with each call: the tools of an AI have none, and each driver would need its own way.
- Refuse a call without a reason: the agent would write anything to get through.
