# 0017. ACP agents don't start

Accepted, 2026-12-24

**Decision:** an agent with `kind = "acp"` doesn't start, and the message says why. Every other agent comes through a driver.
- The refusal comes first, before a worktree, a process or a download.
- `kind = "acp"` is still read, so one such table doesn't stop the daemon or the other agents.
- The ACP client stays in the code, unused, in case the protocol changes.

**Why:** agents run commands through the harness ([0015](./0015-shell-tool.md)), and ACP can't show that they do. [Its agents run their tools themselves](https://agentclientprotocol.com/protocol/v1/tool-calls), and no capability says otherwise. A driver knows its agent, so it can turn that agent's own tools off.

**Rejected:**
- Start with a warning: the rule would hold only for some agents.
- Offer the harness's terminal through ACP: an agent may ignore it, and [version 2 removes it](https://agentclientprotocol.com/rfds/v2/client-filesystem-terminal-capabilities).
- A key where you vouch for an agent: you can't check it either.

**Cost:** OpenCode, Gemini CLI and other ACP agents need a driver of their own.

**Limit:** the harness trusts a driver to turn those tools off. Use only drivers you trust.

**Reopen if** ACP lets a client check which tools an agent has.
