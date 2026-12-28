# 0094. Cached tokens count only in the cost

Accepted, 2026-12-28. Changes what a token limit counts in [0008](./0008-per-agent-spend-cap.md), [0057](./0057-spending-limits-are-changed-in-the-harness.md) and [0074](./0074-one-daemon-that-ends-cleanly.md).

**Decision:**
- A driver may send `cached_input_tokens` in `usage`: how many of `input_tokens` the provider read again from its cache. `input_tokens` stays the whole input.
- Every token limit leaves them out: of all agents in a day, of one agent, and of a team's goal. The cost limits don't change, and the cost has them.
- What was read again is counted apart, and shown beside the tokens: in the spending limits, at the end of a turn and in `:Harness usage`.
- A driver that doesn't send the field has every token counted, as before. So does a new driver with an older harness.
- More cached than input counts as all of the input, so nothing is ever taken off the output.

**Why:** an agent sends the whole conversation with each step, and the provider reads most of it from its cache, 10 to 40 times cheaper. Those tokens were nearly all of the count. An estimated task of 4.2 million tokens has 180 thousand new ones: it passed the 2 million of a day after one or two dollars, far from the 25 dollars.

**What this loosens:** the token limits let an estimated 12 to 25 times more through. What is read again is held back by the cost limit alone. An AI that reports no cost has no limit on it.

**Rejected:**
- A weight for each cached token: prices differ by model, the figure on screen would be no real count, and the cost already is that sum.
- A higher default: it also loosens the limit for an AI that caches nothing.
- Leaving them out of `input_tokens`: an older harness would count less without anyone knowing.
