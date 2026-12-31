# 0122. An agent runs a passing test once

Accepted by Rue, 2026-12-30, with [0121](./0121-a-review-is-tested-only-for-someone.md).

**Decision:**
- **Tests that passed don't run again on the same files.** `shell_cargo` remembers the last state of the files on which this agent's tests passed, and with which arguments. The same `cargo test` on it answers how many passed and says that nothing ran.
- **Agents are told to test what they changed.** The tool's description says so, and that the review runs all the tests.

**Why:** a test run that repeats another costs minutes of the machine and tells nothing. On this repository all the tests take 3 minutes even when nothing changed, and those of one module take 0.1 s, or 19 s after a change.

**What does not change:** the review still runs everything, on its own copy, and looks at nothing that an agent ran ([test proofs](../test-proofs-design.md)). So a test that an agent leaves out is found there, before you accept.

**How:** the state of the files is the fingerprint of the [verify loop](../verification-design.md): the commit and every changed or new file that Git doesn't ignore. It is taken before and after a run. Only a run that ended, tested something, passed whole and left the files as they were counts. It is in memory, for one agent, until it stops.

**Rejected:**
- Pick the tests for the agent from the code map: links are missing, so it would skip tests that matter without saying so.
- Refuse a run of all the tests: sometimes it is the right one.
- Keep failures too: a failure is what an agent runs again to understand.

**Limits:**
- A change only to an ignored file doesn't run the tests again. Any other edit does.
- A test that passes only sometimes answers from its first pass. Other arguments, such as another `--test-threads`, run it again.
- The hint about what to test is advice to the model. How much it saves is not measured.
