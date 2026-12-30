# 0109. A link follows `use`, and a path through a type uses the type

Accepted, 2026-12-29.

**Decision:** three kinds of names that had no link in the code graph now have one:

- a name that a module gives through its own `use` (`pub use dialog::render`), up to 32 `use` items for each name;
- the type in a path (`Disk::Full`, `Disk::default()`), whose variants and derived methods aren't symbols;
- a path that isn't called: a constant, a variant, a function given as a value.

A type and its own `impl` blocks are one target, so a name of it is a sure link.

**Why:** `find_uses` tells an agent who uses a symbol before the agent changes it, and it left out real users. Of the files that name a symbol, for 130 symbols of each project:

| | Before | Now |
|---|---|---|
| Files found, ruvi-harness | 113 of 133 | 128 of 133 |
| Files found, Ruvi | 114 of 164 | 155 of 164 |
| Sure calls that are right, ruvi-harness | 97.0% | 97.0% |
| Sure calls that are right, Ruvi | 96.6% | 96.7% |

The last two rows compare the calls with what the compiler calls, as in [decision 0108](./0108-a-common-name-proves-no-link.md). Reviews use the same graph, so they see more of what a change may break.

**Rejected:**
- A text search inside `find_uses` for what the graph misses: it would hide the gap from the review, which has the same one.
- Every single name as a reference: a local variable `left` would use a function `left`.

**Limits:** a `use` inside a function, macro bodies and trait objects still hide a use. The answer says that it goes by name.
