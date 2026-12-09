# ADR-0001: Decisions are recorded by subject

Status: Accepted 2026-12-09; revised 2026-12-09

## Context

Readers need one place to find the current decision on each subject.
Decisions drift when they exist only in chat logs or scattered notes.
A chronological amendment log forces readers to follow several records.

## Decision

`docs/adr/` holds one record per subject with the filename
`NNNN-<slug>.md`. Numbers follow creation order. Never reuse a number.
Each record states the current decision in five parts:

1. A title states the subject in one sentence.
2. A status line uses `Accepted <date>; revised <date>`.
3. The context explains why the decision matters.
4. Full sentences state the decision.
5. Bullets state the consequences.

Record a decision when it has a real alternative and costs work to
reverse. Explain small tool choices beside the dependency in
`Cargo.toml`. Put research findings without a decision in `research/`.

When a decision changes, update its record in the same commit as the
code. Update the revised date. Keep short descriptions of rejected
alternatives with the evidence that supports their rejection.

Remove text that no longer applies. `git log` keeps the history.
Keep each record under about 80 lines. Wrap prose at 78 columns.

## Consequences

- One record explains why `tx` uses a design.
- `git log -p` keeps the decision history for each record.
- Records become incorrect unless they change with the code.
