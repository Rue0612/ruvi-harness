# 0104. Plan mode has the same tools, and refuses the ones that write

Accepted by Rue, 2026-12-29. Changes rule 10 of `AGENTS.md`, which left write tools out of the schema in Plan mode.

**Decision:** an agent sees the same list of tools in Plan and Build turns. In a Plan turn, every tool that writes is refused when it is called.

**Why:** providers keep what they already read only while the start of the request stays the same, and the tools come first. Each change of mode made the model read the whole conversation again. That also happened by itself after every turn that ends in a review, because the agent explains it in a Plan turn ([0068](./0068-the-agent-explains-its-review.md)). On Opus and Sonnet 5.6, text read again this way costs 25 times what kept text costs.

**What still protects you:**
- The daemon refuses its own write tools in Plan mode, and answers no to every permission a Plan turn asks for ([0004](./0004-tool-permission-asks.md)).
- A driver whose agent has write tools of its own must refuse them too. The Claude driver does it twice: with a rule in Claude Code and in the driver.
- An agent's worktree can be written in every mode, as before, so an agent's own write tools depend on its driver.

**What is lost:** a tool that isn't there can't be called at all. Now a refusal has to work.

**Rejected:**
- Only for the explanation of a review: changing the mode by hand would still pay for the whole conversation.
- Leaving the list as it was: the safest, but the largest waste measured.
