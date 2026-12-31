# 0127. Room for commands comes first

Accepted, 2026-12-31. No limit goes up with it.

**Decision:** a project takes one more agent only while every command that has a place ([0123](./0123-commands-wait-for-their-turn.md)) also has a sandbox. Of the 64 sandboxes that Ruvi gives a project at once ([0083](./0083-ruvi-makes-every-sandbox.md)), the harness keeps:
- `max_global_small_commands` for small commands;
- `max_global_commands` for builds and tests, and as many for added tools;
- 4 for what it runs itself, such as Git.

Agents get the rest: 36 with the default limits, and always at least one. The next one doesn't start, and the message says why and what to do. A task of a team waits until an agent ends.

**Why:** an agent keeps its sandbox while it is open. Measured with scripted agents: with 50 open in one project, Ruvi refused 178 of their 250 `git` calls, and with 64 it refused all. Agents that can't run a command only spend tokens. With this change 36 of the 50 start, and none of their 180 calls was refused.

**Rejected:**
- Let commands wait for a sandbox: agents that are open and do nothing would hold them for hours.
- Close agents that do nothing: the next message would have to open them again, and that is a change you would see.

**Limits:**
- The number 64 is also written in the harness, because Ruvi doesn't tell it. When Ruvi gives more, the harness has to change too.
- With limits for commands so high that nothing is left, one agent still starts, and Ruvi may refuse some commands.
- Reviews and explanations that run beside many agents use the 4 of the harness.
