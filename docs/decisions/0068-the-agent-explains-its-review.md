# 0068. The agent explains its review

Accepted, 2026-12-27. Changes the walkthrough design, §5: tokens were spent only when you asked.

**Decision:** when a turn ends in a review, the agent that did the work explains every node of the map, once, in one Plan-mode turn. The cost is in the chat and on the map. `explain_reviews = false` turns it off.

**Why:** the review is where you understand a change, and only the author knows why it was made. One question for all nodes costs one short answer, on a session that already has the code.

**What stays checked:** the text is the agent's claim. It comes after the harness's facts and warnings, says whose it is, passes the same checks as any explanation, and changes nothing about what a yes needs. The agent isn't told of the test that judged its work.

**Good to know:**
- A message you send meanwhile waits for the explanation.
- A review that opens again shows what was written then, and never spends again.

**Rejected:**
- Only when you ask: a review would open without the why, which is the part you need first.
- One question per node: a turn for each, on the same session.
- Another session or model: it would have to read the code again, and guess why.
