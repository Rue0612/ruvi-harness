# 0108. A name the standard library has too proves no link

Accepted, 2026-12-29. Since [0149](./0149-the-types-written-say-whose-method-a-call-is.md), it holds for a value whose type the code doesn't say.

**Decision:** a call by one name, such as `items.len()`, is `ambiguous` when a method of the standard library has that name, even if only one function of the tree has it. It stays certain with a path (`Store::len`), a `use` of the name, or a function of the same file. The names are a list in `collective` (`std_methods.txt`).

**Why:** the index has names and no types, so `.len()` on a `Vec` counted as a sure call to our own `len`. Compared with what the compiler calls, for every function it could be matched to:

| | Before | Now |
|---|---|---|
| Sure links that are right, ruvi-harness | 80.3% | 97.0% |
| Sure links that are right, Ruvi | 79.7% | 96.6% |
| Links between crates of ruvi-harness, not counting tests (5 are real) | 18 | 5 |

The cost is 4 to 5% of the right links, which now count as unsure. Nothing is dropped: an unsure link stays, and says so.

**Limits:** this says "not sure" where the map can't know. It doesn't find out whose method it is. That needs the types written in the code, and comes later.

**Rejected:**
- Every method call unsure: most of the right links would go with the wrong ones.
- Dropping the link: a review would no longer say that something may be affected.
- Our own `rust-analyzer`: it runs build scripts and macros, which are repository code (cartography design §3).
- Only links to crates in `Cargo.toml`: it gains almost nothing on top of this.

**Reopen if** the map learns the type of what a method is called on.
