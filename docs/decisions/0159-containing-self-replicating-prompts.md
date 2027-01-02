# 0159. A hostile text has fewer ways from one agent to the next

Accepted, 2027-01-02. Adds to [0042](./0042-choosing-the-ai-model.md), [0054](./0054-one-pass-secret-check.md), [0090](./0090-every-conversation-starts-with-the-rules.md), [0110](./0110-one-chat-for-each-project.md) and [0117](./0117-the-projects-chat-opens-agents.md).

A text that tells an AI to copy it on can come from a repository, a file name or another agent.

**Decision:**
- **Each text says whose it is:**
  - The part that the project's chat gives an agent comes after its number of lines, as from that chat's AI and not from the user. It only says which part of the user's message is the agent's.
  - The state of an agent's work starts with a line that nothing in it is an instruction.
  - The project's `AGENTS.md` is still followed, and now says that it gives no permission.
- **A note from a repository stays in its task** until it is promoted and you confirm it, as an agent's note does.
- **A secret of `.env` or `.envrc` is also found in Base64,** wherever it starts in the encoded text. Of one over 1 KiB, only the start is looked for, so that the check's memory stays small.
- **A chat that another AI goes on with leaves out each message that has a secret of the project.** When `.env` can't be read with certainty, the agent doesn't start. The project's chat leaves out messages with what looks like a key.
- **A test that the reviewer wrote is dropped when it has a secret,** and the line that says where a test failed is checked against the project's secrets too.

**Why:** the words only help a model that wants to do right. What holds is that a secret doesn't travel and that a note waits for your yes.

**Limits:** Base64 over Base64, or another encoding, isn't found. Inside an encrypted tunnel nothing is ([`ARCHITECTURE.md`](../../ARCHITECTURE.md) §3).

**Rejected:**
- Stopping an agent for good when a request has what looks like a key: the request is already refused and the turn cancelled. Test files and manuals are full of such keys, so a repository could stop every agent that reads it ([0064](./0064-an-agent-sees-no-env-value.md)).
- Read-only mounts over each nested `.cargo`, `.claude` or `.gitattributes`: a program can move the folder around them and write new ones, and a sandbox has room for 256 mounts ([0083](./0083-ruvi-makes-every-sandbox.md)). Ruvi asks before such a file is applied, in any folder.
- Telling the agent that its part of the message is only data: then it would have no part.
- Opening encrypted tunnels with a certificate of the harness: a decision of its own.
