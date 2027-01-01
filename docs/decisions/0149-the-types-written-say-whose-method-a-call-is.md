# 0149. The types written in the code say whose method a call is

Accepted, 2027-01-01. Extends [0108](./0108-a-common-name-proves-no-link.md) and [0109](./0109-links-through-use-and-types.md).

**Decision:** the code map follows a value to its type, so `disk.save()` is linked to the `save` of `Disk` and to no other.

- The parser helper reports what each method is called on, and the types written in each file: of a parameter, a field, a `let` and a constant, and what a function gives. The daemon joins them across files.
- It uses only what is written. A value that the code says nothing of is looked up by name, as before, and stays unsure.
- On a value of a trait, the trait's method is a sure link, and the one of each type that implements it is an unsure one.
- A method of the standard library, or of a type from another library, is no link to ours.
- The crate's own code never names what is in `tests/`, so that isn't a candidate for it.

**Why:** most methods share their name with others (`new`, `get`, `save`), and a name doesn't say whose it is. Compared with what the compiler calls:

| | ruvi-harness, before | Now | Ruvi, before | Now |
|---|---|---|---|---|
| Sure links that are right | 97.3% | 99.6% | 96.9% | 99.4% |
| Real calls with a sure link | 59.9% | 79.2% | 66.5% | 83.1% |
| Real calls with an unsure link | 19.7% | 5.2% | 14.3% | 2.8% |
| Unsure links in all | 87,061 | 32,301 | 108,189 | 37,430 |

The rest of the real calls are mostly to methods that `derive` writes, which are no symbols.

**Security:** nothing is looser. The daemon checks the new fields like the others: their number, the length of each name, and how deep a type goes. The format between the daemon and the helper is version 4, and each refuses the other's older or newer version.

**Limits:**
- 21 of 72,179 real calls that had a link, sure or not, have none now. Before, they were linked by name alone.
- The links of Ruvi's 140,000 lines take about 0.15 s more for each new tree.
- Not followed: what a closure gives, `dyn` and generics beyond their first trait, macro bodies, and a type that a library's function gives.
- A type that implements `Deref` may lend another's methods, so one that it doesn't have itself is looked up by name.

**Rejected:**
- `rust-analyzer`: it knows every type, but runs build scripts and macros, which are repository code (cartography design §3).
- The types worked out in the helper: it sees one file at a time, and the types are in others.
- Real type inference: a second compiler to keep, for the few calls that are left.

**Reopen if** fewer than 95% of the sure links are right in another project.
