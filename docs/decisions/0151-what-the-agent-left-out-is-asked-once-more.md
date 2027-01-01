# 0151. What the agent left out is asked once more

Accepted, 2027-01-01. Changes [0068](./0068-the-agent-explains-its-review.md), which asked once and said nothing of a part without a text.

**Decision:** when the agent leaves parts of its review without an explanation, the harness asks it one more time, only about those. A part that still has none says `Not explained` on its box, in the color of a warning, and the chat and the map's first box say how many there are. `explain_reviews = false` asks nothing and marks nothing.

**Why:** a part that nobody explained looked like one with nothing to say. You should see it without opening the box.

**How it works:**
- Both turns are part of the first opening, and the cost shown is the sum of both. A review that opens again still never spends.
- A refused text (code, control characters, a secret) counts as left out. So does one that finds no room beside the harness's facts, but it is only marked.
- There is no second turn after one that you cancelled, that reached a spending limit, or that the plan cut. If the second turn fails, the first texts stay.
- The title and the text of the pull request are not asked for again: without them, the harness writes them from the map.
- A test that judged the work is marked too. The agent is never asked about it, because it must not learn of it.
- A review that opens again with nothing kept, as with `saved_chats_days = 0`, has every part marked.
- Both questions ask for complete sentences in everyday words, and say how long a text may be, so that it isn't cut in the middle.

**What stays the same:** the text is the agent's claim, and a mark changes nothing about what a yes needs.

**Rejected:**
- Asking until nothing is missing: an agent that can't answer would spend without end.
- Refusing the review until every part has a text: it would push the agent to write filler, and you could not read the change.
- Judging whether a text is clear: only another model could, for tokens on each review.
