# 0007. `fallback_backends` is renamed `fallback_agents`

- Status: accepted
- Decided by: Rue, 2026-12-16

## Context
Decision `0006` renamed the `[plugin.ruvi-harness.config.backends.<id>]`
tables to `agents` and refuses `backends`, but the key that lists ids from
those tables is still called `fallback_backends`. A config now declares
`agents` and then orders them under a key that says `backends`. Config error
messages, `:Harness` text and agent runtime errors also still say "backend".

No release contains `0006` yet (v0.1.4 reads `backends`), so the next release
already breaks agent configs. Renaming now keeps that to one break.

## Decision
- `[plugin.ruvi-harness.config] fallback_backends` is renamed
  `fallback_agents`. Its type, default (`[]`) and meaning are unchanged.
- `fallback_backends` is refused with an error that names `fallback_agents`
  (no alias and no deprecation window: there are no users yet).
- Text the user reads says "agent": config errors, `:Harness` messages,
  prompts and completion, and agent runtime errors.
- The daemon's JSON-RPC names (`backend/list`, its `backends` result, and the
  `backend` field of `agent/start`, `agent/list` and `agent/confirm`) and the
  internal Rust type names (`AgentBackend` and friends) are unchanged.

## Rationale
- One word for one thing: the ids in `fallback_agents` are the ids of the
  `agents` tables and of `:Harness start <agent>`.
- The refusal follows `0006`, and tells the user what to write instead of
  listing every known key.
- The JSON-RPC names are read by no user config, and renaming them would make
  a daemon left running from an older build fail against the new plugin.

## Alternatives rejected
- **Keep `fallback_backends`:** the config keeps two words for one thing, and
  renaming it later is a second break.
- **Accept `fallback_backends` as an alias:** code and documentation to carry
  for users who do not exist.
- **Amend `0006` instead of adding this record:** `0006` is accepted and
  merged; editing it would change what Rue is recorded as having decided.
- **Rename the JSON-RPC names too:** a wire protocol change that fixes nothing
  the user configures; it can be decided on its own.
