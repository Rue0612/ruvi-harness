# 0014. The proxy checks every request that carries the API key

Accepted, 2026-12-24. Extends [0002](./0002-credential-hosts-tls-origination.md).

**Decision:** a credential host takes only model conversations, and the proxy reads each one before it adds the key.
- No `CONNECT` tunnel to that host.
- Only `POST /v1/messages`, `POST /v1/messages/count_tokens`, `GET /v1/models` and `GET /v1/models/<id>`. These are the paths in [Claude Code's gateway guide](https://code.claude.com/docs/en/llm-gateway-protocol).
- The key from the config is the only credential sent. `Authorization`, `x-api-key` and `Cookie` headers from the agent are dropped.
- Refused in the body: tools that run on the server (web search, web fetch, code execution, MCP) and tool types we don't know, `mcp_servers`, `container`, and images or documents given by link or by stored file.
- The body must be one plain JSON object with no repeated field. It is checked and sent as it came, never rewritten.
- The rules are the same for every host in `inject`, so an API that doesn't speak Anthropic Messages can't be used with an injected key.

**Why:** we treat agents as hostile. The allowlist decides which host they reach, and these rules decide what they can ask of it with your key. The agent's own tools, tool search and the advisor keep working. New fields and beta headers pass, so a new Claude Code release rarely needs a change here.

**Rejected:**
- An allowlist of every body field: the guide says new fields arrive with each release, and each one would break agents.
- Rewriting the body to remove what isn't allowed: it hides the refusal and breaks prompt caching and thinking signatures.
- Letting other APIs through unchecked: the rule would then depend on the host name. Another API gets its own rules when a driver needs it.

**Costs:** Claude Code's own web search doesn't work with an injected key. If the API gains a new kind of tool or link, this list must change with it.
