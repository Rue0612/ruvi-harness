# Flight recorder design

Accepted. Recording is built, the `:HarnessStats` screen isn't. Code cites the section numbers.

## 1. What the daemon sees

| Event | Source | Exact? |
|---|---|---|
| Tokens of a turn | The driver, or the proxy on credential hosts | Driver: as reported. Proxy: yes. Subscription: `unknown` |
| Tool call | The agent (ACP `tool_call`) | Name and a short summary |
| **Denied** | The daemon's own answer, or a shim's refusal | Yes |
| **Failed** | ACP `failed`, or a shim's exit code | ACP: as reported. Shim: yes |
| **Repeated** | Calls the daemon serves | Yes. It can't see the agent's own tools |

No provider reports tokens per call, so a wasted call records its **bytes**, with an estimate of 4 bytes per token, always labelled as one.

## 2. Storage

`<data-dir>/stats/<task_id>.jsonl`, append-only. File `0600`, directory `0700`.

```json
{"v":1,"t":"start","at_ms":0}
{"v":1,"t":"turn","agent":"…","turn":3,"input":0,"cache_read":0,"cache_write":0,"output":0,"source":"driver"}
{"v":1,"t":"injected","agent":"…","turn":3,"bytes":0,"what":"tool_result"}
{"v":1,"t":"wasted","agent":"…","turn":3,"tool":"…","reason":"denied","bytes":0}
```

- `source`: `proxy`, `driver` or `unknown`. `what`: `push_block`, `tool_result` or `output_read`. `reason`: `denied`, `failed` or `repeated`.
- Arguments and results are **never** stored, only their size, and for repeats their SHA-256 (`args_sha256`, `result_sha256`).
- Tool names are cut to 128 characters, with no control characters.
- At 4 MiB it writes `truncated` and stops.
- It's deleted with the task's capsule. A newer `v` opens read-only.

**Rejected:**
- Memory only: lost on restart, and the benchmark needs it.
- SQLite: a new dependency.

## 3. Steps, all done

1. `collective::stats::log`: records, limits and versions.
2. `turn`, and `wasted` when denied. A turn is `driver` only if every `usage` has both token counts. If the log can't be written, the agent goes on, and the daemon says so once.
3. `failed` and `repeated`, from the shims:
   - Failed: the command didn't start, was killed or timed out, or `git` exited with 128. Exit 1 is an answer.
   - A `cargo` run with failures is `failed_test`, counted apart, because a failing test can be useful.
   - Repeated: same tool, arguments and result, over the last 4096 calls of an agent.

## 4. Reopen if

A provider reports tokens per call.
