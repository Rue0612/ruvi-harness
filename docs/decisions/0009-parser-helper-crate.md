# 0009. The `syn` parser is a fifth crate

Accepted, 2026-12-17

**Decision:**
- `ruvi-harness-indexer` builds only the parser. It reads files on stdin and writes limited symbol records on stdout. The daemon runs it in the sandbox and checks its output.
- It depends on `collective`, `syn` and `proc-macro2`. The daemon never depends on it, and CI checks that with `cargo tree -p ruvi-harnessd`.

**Why:** repository source is hostile, and `syn` has no nesting limit and uses `unsafe`. A separate crate is the only way to be sure that the daemon never links it.

**Rejected:**
- A `parser` feature in `collective`: Cargo joins features in a workspace build, so the daemon could end up linking `syn`.
- A binary in `ruvi-harness-sandbox`: puts a parser in the security crate, with the same feature problem.
