# Writing a tool for agents

A tool is a program that the harness calls for an agent ([decision 0114](./decisions/0114-tools-you-add-speak-mcp.md)). It lives in its own repository, and Ruvi installs it from its releases as a sidecar, like a driver (`:help plugin-api`).

## What it says of itself

In `ruvi-sidecar.toml`, beside what Ruvi reads:

```toml
[tool]
name = "probe"                        # a-z, 0-9 and single _, up to 32 characters
description = "What it does and when to use it."
needs = ["terminal", "run-project"]   # nothing else exists, and the user has to allow each

[tool.input_schema]                   # JSON Schema of the arguments
type = "object"
required = ["text"]
properties = { text = { type = "string" } }
```

Agents read the name, description and schema in every conversation, so keep them short. Together they may have 8 KiB.

## What it gets

- It starts without arguments, in the agent's worktree, which it can read and change. It has no network.
- `TMPDIR` is its own, and is deleted when it ends.
- With `run-project`, `CARGO_TARGET_DIR` has what the agent built, and it can run that. With `terminal`, it can open terminals.
- It starts at the agent's first call and stays open for the next ones, until the turn ends or it isn't used for a while. It gets no warning: its whole sandbox ends at once.

- With `picture`, its program can also draw (below).

## Pictures

A tool that shows something can answer with a picture of it, as the user would see it. It can't draw where it runs: there it sees nothing of the user's terminal, and the agent's project could change the picture. So it needs `picture`, and says what to draw in its answer, beside its text:

```json
{ "type": "resource", "resource": { "uri": "ruvi-harness:picture", "text": "what to draw" } }
```

The harness then starts the tool's own program with `--picture`, in a sandbox for this one picture. It gets the text on standard input, and has 20 seconds to write one PNG file in base64 on standard output and end with status 0. When it can't, what it writes on standard error is told to the agent, so say there what the user has to install.

- It reads the system and, with `terminal-look`, the settings and fonts of the user's terminal, in the user's `$HOME`. It sees no project and has no network.
- It can open terminals, run the system's programs, and write and make sockets in `/tmp`, which is its own and is deleted.
- The text comes from where the project runs. Treat it as hostile.
- One picture for each answer.

## How it talks

[MCP](https://modelcontextprotocol.io/specification/2026-07-28) over stdio, revision `2026-07-28`: one JSON message on each line. The harness only sends `tools/call`, one at a time.

- Answer within 2 minutes, in one line of up to about 1 MiB, with `text` and `image` (`image/png`) content, and at most one picture to draw. Set `isError` when the call failed.
- Notifications are ignored. Questions back to the client (`input_required`) are not supported.
- Anything else on standard output ends the program. Standard error goes nowhere.
- Control characters in a text are shown as `\u001b`, so parse a terminal's output instead of passing it on.
- Text longer than a page is cut, and the agent gets a handle to read the rest.
