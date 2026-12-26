# 0036. Tasks that share a contract are tested together

Accepted, 2026-12-26. Details sections 3 and 5 of [the Collective's design](../collective-design.md), and uses the stubs of [0035](./0035-contracts-and-their-stubs.md).

**Decision:**
- **Both sides start at once,** each with stubs. Those of what a task uses are a commit of the harness, so they are no part of its review. Those of what it provides are its own to fill.
- **First alone.** Each task passes its own test on its own work, and then the parser helper checks that it keeps its contracts. If a test stops at a stub that another agent still writes, it neither passes nor fails: the next step decides.
- **Then together.** When the providers passed too, the harness joins the works on the commit the user of the contract started from, and runs that task's test there. The map shows `joining` meanwhile, and your review comes after.
- **A failure goes back to both.** The same agents open again, each with its memory. It counts as a try for the task whose test failed. For a provider it doesn't: its own test passes, and it may be right.
- **What you accepted stays accepted.** Only the other side goes back.
- **When a provider changes again,** in a review or after a failure, those that use its work are tested again.
- **What each side hears** is the name of the test, one of a few fixed sentences, compiler error codes, and a file that the plan or your commit already has. Never a comment, code, a line of output or a line number: an agent's own code can print any of those.
- **Each task has its own copy and build,** which no agent sees. They go when the goal is over.
- **`team/start` refuses a plan whose stubs can't be written,** and `agent/list` answers the `contracts` of each goal, with owner, users and version. The version is 1 until agents change the contract ([0043](./0043-forms-between-agents.md)).

**Why:**
- Two tasks can each pass alone and still not fit. Finding it before your review saves you a review of both.
- Neither side is known to be wrong, so both look.

**Rejected:**
- Give both the whole error: a panic is text that the other agent wrote.
- Send only the user of the contract back: a wrong provider would never hear it.
- Start the user of a contract after its provider: that is what `after` is for, and it is slower.

**Limits:**
- A plan with contracts needs the parser helper. If it can't run, the team pauses.
- An agent could still pick which known file or error code the other hears.
- The joined test starts from the commit the task started from, not from what you changed since. The proofs of your review use your files ([0029](./0029-proofs-on-your-files.md)).
- Accept the provider first: until then, the project lacks what the other task uses, and its proofs fail.
