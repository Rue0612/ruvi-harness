# Decision records

One short file per harness-local architectural decision, named
`NNNN-short-title.md` (next free number, zero-padded to four digits, starting
at `0001`).

Cross-repository decisions shared with the Ruvi editor (including ADRs `0005`,
`0006`, `0008`, `0009`, `0010`, and `0012`–`0018`) live in
[`Rue0612/ruvi/docs/decisions/`](https://github.com/Rue0612/ruvi/tree/main/docs/decisions)
and are summarized in [`../../ARCHITECTURE.md`](../../ARCHITECTURE.md).

Read both this directory and the referenced Ruvi ADRs before proposing changes
to an area they cover. Reopen a decision only with new facts, and name them in
the new record, which then supersedes the old one (set
`Status: superseded by NNNN` on the old file).

## Template

```markdown
# NNNN. Title

- Status: accepted | superseded by NNNN
- Decided by: Rue, YYYY-MM-DD

## Context
What problem or constraint forced a choice.

## Decision
What was chosen.

## Rationale
Why this option wins.

## Alternatives rejected
Each option considered and why it lost.
```
