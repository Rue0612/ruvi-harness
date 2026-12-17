# 0009. The `syn` parser helper is a fifth crate

- Status: accepted
- Decided by: Rue, 2026-12-17

## Context
[`cartography-design.md`](../cartography-design.md) §1 puts `syn` in a
confined helper process that the daemon never links: repository source is
hostile, `syn` has no error recovery or nesting limit, and it contains
`unsafe`. The design did not say which crate builds that helper. `collective`
keeps the pure, parser-free parts (symbol records, the `ast1` hash encoding).

## Decision
- A new workspace crate, `ruvi-harness-indexer`, builds only the helper
  executable. It depends on `collective` and on `syn`/`proc-macro2`
  (design §7). It reads blob bytes on stdin and writes bounded symbol records
  on stdout; `ruvi-harnessd` runs it under `ruvi-harness-sandbox` and
  validates its output with `collective::cartography`.
- `ruvi-harnessd` never depends on it, so `syn` is never linked into the
  daemon. `cargo tree -p ruvi-harnessd` shows this, and CI checks it.
- The workspace becomes five crates; `AGENTS.md` rule 4 and `ARCHITECTURE.md`
  are updated in the PR that adds the crate. The graph stays acyclic:
  `collective` ← `ruvi-harness-indexer`, and `collective`,
  `ruvi-harness-sandbox` ← `ruvi-harnessd` ← `ruvi-harness`.

## Rationale
- A separate crate is the only option where "the daemon never links `syn`"
  holds by construction and can be checked mechanically.
- A standalone executable with a stdin/stdout contract could later ship as its
  own plugin or sidecar (Ruvi ADR 0025) if it proves useful elsewhere. That
  would need the record format frozen and versioned, and the host would still
  have to confine it; it is not planned now.

## Alternatives rejected
- An optional `parser` feature in `collective` with a helper binary: keeps
  four crates, but Cargo unifies features across a workspace build, so a
  `cargo build --workspace` (the release) could compile `syn` into the
  `collective` the daemon links. A weaker guarantee.
- A binary in `ruvi-harness-sandbox`: adds a `sandbox` → `collective` edge,
  puts a parser in the pure security crate, and has the same feature problem.
