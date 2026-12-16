# 0005. Agent chat tab in v1

- Status: accepted
- Decided by: Rue, 2026-12-16

## Context
Talking to an agent today means `:Harness prompt <id> <text>`, and the whole reply arrives at the end as one clipped status message. `agent/prompt` returns only when the turn ends. The real agent UI (Focus Mode, Wave 2.3) was planned for v2.

## Decision
- Bring a minimal agent screen forward to v1. `:Harness chat <id>` (and later a key or home action) opens a new tab rooted at the agent's worktree, with a transcript buffer and an input box docked at the bottom (Ruvi ADR 0022: `tab/open { transcript: true }`, `ui/input/*`). Never a side panel or split (Ruvi ADR 0004).
- The daemon streams each turn: while `agent/prompt` runs, it sends `agent/output { id, turn, kind, text }` notifications to the calling peer. `kind` is `text`, `tool` or `status`. The final response is unchanged, so the `:Harness prompt` path keeps working.
- The plugin appends the chunks to the transcript buffer with `editor/stream`, and sends each `ui/input/submit` as a new `agent/prompt`. Tool-permission asks keep using `ui/confirm` (decision 0004).
- `:Harness` subcommands stay as shortcuts and for scripting.

## Rationale
- Chat in a tab is how people expect to talk to an agent (opencode-style), and it keeps one window on screen.
- Streaming over the existing connection adds no listener and no new trust boundary. Chunks are agent output and stay untrusted data: sanitized by Ruvi and never interpreted.

## Alternatives rejected
- Keeping `:` as the only way in: unusable for real conversations (Rue).
- A side panel: against Ruvi ADR 0004 (Rue).
- Polling the daemon for partial output: wasted wakeups and idle CPU.
