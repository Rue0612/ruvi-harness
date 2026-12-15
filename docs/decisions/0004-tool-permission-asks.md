# 0004. Tool-permission asks go to Ruvi's choice dialog, one at a time

- Status: accepted
- Decided by: Rue, 2026-12-15

## Context
A coding agent asks before it runs a tool such as a shell command: the
Claude Code driver sends `driver/request_permission` (`{tool, summary,
input}`), and an ACP agent sends `session/request_permission` with its own
options. Until now `ruvi-harnessd` denied every such ask, so agents could edit
files in their worktree but never run a command. The person who started the
prompt is in Ruvi, on the other end of the daemon socket, and Ruvi already
has a standard choice dialog that plugins open with `ui/confirm`.

## Decision
- `agent/prompt` takes `confirm: true` when the client can ask its user.
  While that turn runs, the daemon sends `agent/confirm` back on the same
  connection, once per ask:
  `{id, backend, tool, summary, input, timeoutSecs}`, with `tool` and
  `summary` cut to 200 characters and `input` given as compact JSON cut to
  1500. The client answers `{"allow": true}` to let the tool run once.
- Only an explicit `{"allow": true}` allows. No answer within the backend's
  `permission_timeout_secs` (default 300), an error, a closed connection or
  anything else denies. A request without `confirm` or a turn in Plan mode
  denies without asking.
- The plugin shows `ui/confirm` with two choices, Deny (also what closing
  the dialog picks) and Allow once. Without the `ui` grant it does not set
  `confirm`, so tools are denied.
- A driver gets `{"decision":"allow"}` or `{"decision":"deny"}`. An ACP agent
  gets its `allow_once` option or its `reject_once` option, and `cancelled`
  when that option is missing. The harness never picks `allow_always`.
- Each decision is logged on the daemon's stderr with the agent and tool.

## Rationale
The person decides each command as it comes, in the dialog every Ruvi
plugin uses, and the safe answer is the default everywhere: silence, a
crash or a lost connection all leave the tool unrun. Asking on the request's
own connection needs no new socket, no listener in the plugin and no
correlation between connections. The input is shown so the user can see
what would run, and cut so a large input can't fill the dialog.

## Alternatives rejected
- **Allowlist in `config.toml` that grants tools without asking:** easy to
  get wrong and silent; it can come later as its own decision.
- **"Allow always" choices:** one click would grant a session-wide power the
  user can't see or take back from Ruvi.
- **Keep denying everything:** agents can't build or test, which makes them
  much less useful.

## Notes
The wait for an answer counts against the turn's `turn_timeout_secs`. If
the daemon stops waiting first, the dialog stays open in Ruvi and its late
answer does nothing.
