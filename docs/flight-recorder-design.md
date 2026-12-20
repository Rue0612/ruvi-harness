# `:HarnessStats` flight recorder: what is observed and how it is stored

- Status: **accepted** (merged in #52); step 1 of §3 is `collective::stats::log`
- Scope: `TASKS.md` Wave 1.2 "Record wasted tool calls (denied, failed,
  repeated) and their token cost in the flight recorder" and Wave 1.3
  `:HarnessStats`; `docs/memory-design.md` §8.
- Already merged: the pure types `collective::stats` (`TurnUsage`,
  `TokenSource`, `WastedCall`, `TaskStats`, #37). Nothing records or stores
  them yet.

## 1. What the daemon can observe

| Event | Source today | Reliable? |
| :--- | :--- | :--- |
| Turn token counts | `AgentEvent::Usage` (driver-reported, may be partial); the egress proxy on credential hosts (decision 0002) | Driver: as reported. Proxy: exact. Subscriptions: none (`unknown`) |
| Tool call started | `AgentEvent::ToolCall` (ACP `tool_call`) | Name and a sanitized summary only |
| Tool call **denied** | the daemon's own answer to a permission ask (decision 0004), and shim/MCP deny lines | Exact |
| Tool call **failed** | ACP `tool_call_update` with status `failed`; non-zero exit of a shimmed command | ACP: as reported by the agent. Shims: exact |
| Tool call **repeated** | only calls the daemon serves itself (MCP tools, shims) carry full arguments and results | Exact for those; not detectable for the agent's own built-in tools |

**Token cost of a wasted call.** No provider reports per-call tokens. The
recorder stores the **bytes** the call put into the context (arguments plus
result as the agent received them) and derives an estimate with one named
bytes-per-token constant, always labelled `estimate`. Turn counts stay
measured-or-`unknown`, never guessed (§8).

## 2. Storage

Stats are per task (a task can span repositories), never contain command
output or file contents, and are needed after a daemon restart for the
benchmark and `:HarnessStats`.

| Option | For | Against |
| :--- | :--- | :--- |
| a. In memory only | Nothing to version | Lost on restart; the benchmark cannot use it |
| **b. Append-only JSONL per task, same pattern as the memory event log** | Already reviewed pattern (single writer, `0600`, size cap, `v` on every line, one migrator per step); readable with `jq`; zero new crates | One more on-disk format to keep stable |
| c. SQLite | Queries | New dependency; memory design §3 already rejected it as source of truth |

**Recommendation: b.**

- Path: `<data-dir>/stats/<task_id>.jsonl` (`task_id` validated like capsule
  ids), mode `0600`, directory `0700`.
- One JSON object per line, every line carries `"v": 1`:
  - `{"v":1,"t":"turn","agent":"…","turn":3,"input":…,"cache_read":…,"cache_write":…,"output":…,"source":"proxy|driver|unknown"}`
  - `{"v":1,"t":"injected","agent":"…","turn":3,"bytes":…,"what":"push_block|tool_result|output_read"}`
  - `{"v":1,"t":"wasted","agent":"…","turn":3,"tool":"…","reason":"denied|failed|repeated","bytes":…}`
- No timestamps in records the benchmark compares (turn numbers order them);
  one `{"v":1,"t":"start","at_ms":…}` line per session for humans.
- Tool names are cut to a named maximum and stripped of control characters;
  arguments and results are **never** stored, only their byte counts and, for
  repeats, a SHA-256 of the canonical arguments and of the result. Those two
  hashes arrive with step 3 as optional fields: version 1 readers ignore
  fields they do not know, so adding them needs no version bump.
- A per-task size cap (named constant); past it the recorder writes one
  `{"t":"truncated"}` line and stops, so a runaway agent cannot fill the disk.
- Deleted with the task's capsule; `forget`/purge rules of the memory design
  do not apply because nothing here is content.
- Newer `v` than the daemon knows: the file is read-only for that daemon and
  `:HarnessStats` says so (same rule as `config_version`, Ruvi ADR 0026).

## 3. Smallest first PR after approval

1. `collective::stats::log`: the record types above, append and replay into
   `TaskStats`, with the cap and version checks (pure + temp-dir tests).
2. Daemon wiring for `turn` (driver `Usage`) and `wasted` with reason
   `denied` (permission asks), which are exact today. A turn is `driver`
   only when every `usage` event in it gave both token figures, else
   `unknown` with no counts; a denied call's bytes are the tool input the
   model wrote. A log that cannot be opened or written never stops the
   agent: the daemon says so once on stderr and stops recording.
3. `failed` and `repeated` arrive with the command shims
   (`docs/command-shims-design.md`), where the daemon sees exit status,
   arguments and results.
   Done: `denied` also covers a console tool's refusal line; `failed` is a
   command that never started, was killed or hit its time limit, or a `git`
   that stopped with its fatal status 128 (status 1 is an answer and is not
   counted, Rue 2026-12-20); a `cargo`
   run that finished with failures is its own `failed_test` record (Rue,
   2026-12-19: a failing test can be useful or wasted), counted apart from
   wasted calls; `repeated` is the same tool, arguments and result as an
   earlier call of the task (the `output_read` handle line excluded),
   remembered for up to 4096 calls per agent, with `args_sha256` and
   `result_sha256`.

## 4. What would change this

- A provider starting to report per-tool-call tokens: store measured cost
  instead of bytes.
- Rue preferring no persistence until `:HarnessStats` exists: option a now,
  b with Wave 1.3.
