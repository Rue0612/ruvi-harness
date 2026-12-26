# 0048. Works of two goals that fail together are only told

Accepted, 2026-12-26. Changes section 5, item 6, of [the Collective's design](../collective-design.md): no agent hears which of its tests failed.

**Decision:**
- **When works of two goals wait for your review, the harness joins them** on a copy of your saved files, the older goal first, and runs the test that judged each one. This costs no tokens.
- **If a test passes with its own work alone and fails with both, both cards of the map say so:** `Fails with:` and the name of the other goal. When both changed the same code and don't join, they say `Same code as:`.
- **No agent goes back to work.** You decide which one to accept.
- **Once you accept one, the other card goes on saying it.** Its agent gets the accepted code when you open it again, before its next step ([0041](./0041-accepted-code-reaches-running-agents.md)). It gets those files as you saved them, so a part that you rejected never reaches it.
- **The warning goes away** when one of the works changes, when a goal is stopped, or when the accepted goal is marked as read. Works that changed are tested again.
- **A test that can't run warns nobody.**
- **It is kept only in memory.** After a restart the tests run again for the works that still wait for you.

**Why:**
- Each agent did what its plan says, and its test passes. Which of the two should change is your decision, not the harness's.
- Two agents that go back at once may both change, and fail again.

**Cost:** each pair of works takes up to four builds, one after the other, in the background. They wait for a free command place like any other.

**Limits:**
- Works are tested in pairs, so three that only fail all together are not found.
- Only the tests that judged the two tasks run, not all of the project's.
- Works that were tested are not tested again when you change your own files. The proofs of each review do that ([0029](./0029-proofs-on-your-files.md)).
- After a restart, a work you accepted before isn't tested with the other one again.
- Accepted code that you have not saved doesn't reach the other agent.

**Rejected:**
- Send the newer one, or both, back to work without asking you.
- Join everything that waits and run every test: a failure would not say which two works cause it.
