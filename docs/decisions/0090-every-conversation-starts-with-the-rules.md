# 0090. Every conversation starts with the rules

Accepted, 2026-12-28

**Decision:** before the first message of a conversation, the harness tells the agent two texts:
- **Your own rules,** from `rules` in `[plugin.ruvi-harness.config]`. They are for every project, come first and win over the project's.
- **The project's `AGENTS.md`,** the one at its top, from your saved files: the same version a new agent starts from ([0041](./0041-accepted-code-reaches-running-agents.md)). It is read from Git, never from an agent's worktree.

How:
- They go in `capsuleContext` of `driver/session_open`, which every driver puts before the first prompt. No driver changes, and none has to know the file's name.
- Each text comes after its number of lines, so nothing in it can pass for your rules or your message.
- An agent of a team hears them too, and so does an agent that takes over a chat ([0042](./0042-choosing-the-ai-model.md)).
- `rules` over 32 KiB stops the daemon from starting. An `AGENTS.md` over 32 KiB, or one that is a link, isn't shown: the agent is told to read it.

**Why:** drivers don't load a repository's settings, because those can also bring hooks and permissions. That left out `AGENTS.md` too, and agents worked without the project's rules.

**Safety:**
- The text only tells. What an agent may do is still what the sandbox and the daemon allow.
- An agent that edits `AGENTS.md` changes its own copy. The next conversation hears the edit only after you accept it.
- A repository you cloned can say anything in its `AGENTS.md`, and the agent now hears it without opening it. It could already read the file.

**Limits:**
- A conversation keeps the rules it began with, so the start of the prompt doesn't change. New rules count for new ones.
- When an AI shortens a long conversation by itself, it can lose part of them.
- An `AGENTS.md` in a subfolder isn't told, and neither is a file that this one names.

**Rejected:**
- Let the agent's program load the project's settings: hooks and permissions of the repository would come along.
- Tell them in every turn: it costs the tokens each time.
- Cut a long text: a rule would be missing and nobody would know.
