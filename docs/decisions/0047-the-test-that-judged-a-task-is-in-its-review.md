# 0047. The test that judged a task is in its review

Accepted, 2026-12-26. Replaces the limit "The review shows the test's file empty" of [0032](./0032-permanent-teams-and-stuck-agents.md).

**Decision:**
- **The review of a task that waits for you also has the test that judged it,** as one more file. You accept or reject it like any other, and the review names it.
- **The agent never gets it.** The daemon adds the test to the commits that the review compares, which are on no branch. In the agent's files the test stays empty, also when it opens again after you ask for changes.
- **You see it once.** A review of later changes starts with the test already in, whether you accepted it or not.
- **The proofs of the review run it too,** with your files as they are now.
- **"Explain" refuses that file** while the task waits for you, since the agent that did the work would answer.

**Why:**
- The test that says the code works should stay with the code. Without it the project got an empty test file, and nothing to catch a later mistake.
- The review is where everything else enters your files, so nothing else has to be learned or trusted.

**Limits:**
- A task whose test you reject isn't accepted by itself, since you didn't accept its whole review. "Mark it as done" does that.
- What the agent wrote in the test's file is replaced, as it was when the test ran.
- Once accepted, the test is your code, and any agent can read it.

**Rejected:**
- Leave the test only in the plan: it is deleted with the goal.
- Write it into your files when you accept the task: code would enter them without a review.
- Commit it on the agent's branch: the agent would see it when you ask for changes.
