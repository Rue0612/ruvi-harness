# 0035. Contracts and their stubs

Accepted, 2026-12-26. Details sections 3 and 5 of [the Collective's design](../collective-design.md) and [0030](./0030-team-plan-format.md).

**Decision:**
- **A contract is one function, method, type or trait,** as its signature in valid Rust. A type or a trait is written whole. Types from other files have their full path (`std::io::Result<()>`), since a stub has no imports.
- **A stub is that signature and nothing else.** A function gets the fixed body `todo!()`. The harness writes it from the text you approved, never from what an agent wrote. In a new file, it also declares the module.
- **Code that already keeps the contract gets no stub.** Code with another signature is replaced, and keeps its comments and attributes.
- **An agent keeps a contract when names and types match.** Comments, attributes, parameter names and bodies don't count, and a path counts only by its last name. The one who provides it must also have replaced the `todo!()`.
- **The parser helper compares them** (`ruvi-harness-indexer --contracts`), confined as always. It answers with fixed values and byte ranges, never with text.
- **What an agent hears about a broken contract** has only words of the plan and of the harness.

**Refused before any agent starts:** a function with a body, a name that isn't the contract's, a method of a type with parameters or of a trait's `impl`, a function that returns `impl Trait`, and a new file that no other file can declare.

**Why:**
- Both agents can build and start at once, each on the same agreement.
- Comparing names and types lets the provider document, derive and import freely.

**Rejected:**
- Compare the text: a comment or an import would break a contract.
- Let the agents write the stubs: two versions of one signature.
- `syn` in the daemon: it never links a parser ([0009](./0009-parser-helper-crate.md)).

**Limits:**
- Two types with one name look the same here. The build of the tasks together tells them apart.
- Whether the stubs build in the project is not checked before the agents start. When they are tested: [0036](./0036-tasks-tested-together.md).
