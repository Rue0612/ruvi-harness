# 0075. A plan that ran out asks once

Accepted, 2026-12-27. Extends Ruvi decision 0016 and decision 0060.

**Decision:**
- When the provider says the plan is out, the turn ends where it is. The agent keeps its session and its worktree, and nothing is sent again without an answer.
- The daemon keeps one question for each agent of the config, which is one plan. Every chat and team on it shares the question, and the answer from any chat or from the pending list counts for all of them.
- The answers are: wait until the plan renews and go on then, go on now with paid extra usage, or stop. A chat also offers another AI, which the user picks in the window of models. When nobody knows the time, "Go on now" takes the place of waiting.
- **Nothing is paid without a yes.** The daemon tells the driver about a yes with `extraUsage: true` in `driver/prompt`. Without it the driver stops the turn as soon as it learns that the account pays, and the daemon starts no other turn on that plan. The yes ends when the plan renews, and paid usage is never the answer selected at first.
- An answer that did not help is asked again. There are no retries.
- `<data dir>/plan-limits.json` keeps the questions and answers, so a daemon that starts again neither pays nor forgets who waits. A wait follows the clock on the wall. It keeps no daemon alive that nobody uses (decision 0074): then the teams go on the next time Ruvi opens.
- The harness knows no AI by name. The name, the reason, the time and whether paid usage exists all come from the driver. Without a time the card only says that the AI has no usage left, and offers neither waiting nor paying.
- A driver tells it with the `quota_exhausted` event, its new field `extra_usage`, and the stop reason `quota_exhausted`. A server that is only busy is an error, not the end of the plan.
- The daemon runs `date` to write the renewal in the user's time zone.

**Why:** the end of a plan is no fault of the work, and one choice about money must not come once per agent.

**What stays:** a provider may tell that it uses paid usage only after the first paid answer. Then one request is paid before the stop.

**Rejected:**
- Going on by itself when the plan renews, without asking: the user may have wanted to stop or change the AI.
- A setting that always allows paid usage: it would spend while nobody looks. `on_quota_exhausted` still takes only `ask`.
- A crate for time zones: one line of text does not pay for a dependency.
