# 0121. A review is tested only when someone waits for it

Accepted by Rue, 2026-12-30: "I don't want to lose any security, I only want the build to be faster."

**Decision:** the checks of a review stay whole, on its own copy of your files. Only runs that tell you nothing go away.

- **A run stops when nobody waits for it:** its review ended, its map is closed, or the files it tests are not yours any more. "Test the tests" stops when its map closes.
- **When you accept other work, the daemon compares.** It joins the review with your files again and looks at the whole trees. The run stops only if one file differs. When you accept the first of an agent's two reviews, the second is often tested on just those files already, and goes on.
- **A review that comes back to the same files uses its own result.** The daemon keeps it in memory for that agent, that review and both trees, the one without its change and the one with it. One different byte in any of them, and everything runs.
- **Only a whole pass is used again.** A failure, a gate that already failed before, a run that was cut or a command that could not start is always tested again.

**Why:** with many agents, the places for commands run out first. On this repository a full build and test takes about 4 minutes with 4 cores. Before, a run whose result was already out of date held its place until the end, and the one that counted waited behind it.

**What does not change:** the review never uses what an agent ran or said, another review's result, or anything on disk. Its copy, its build and its sandbox are as before.

**Rejected:**
- One result for several agents: Rue said no ([verification design](../verification-design.md), §3).
- Run only the tests that a change seems to touch: links in the code map are missing, so it would skip tests that matter.
- Stop every run when any file changes: it would throw away runs that are still right.
- Keep the build for the next review: disk is what runs out next ([0072](./0072-the-harness-builds-small.md)).

**Limits:**
- A result is used again for as long as the daemon runs, also after you update the compiler. Any change to a file tests it anew.
- A test that passes only sometimes is not run again on the same files.
