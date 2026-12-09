# ADR-0001: Decisions are recorded by subject

Status: Accepted 2026-12-09

## Context

Project decisions drift when they live only in chat logs or scattered
notes. A chronological log of small amendments forces a reader to walk
a chain of records to learn what holds today.

## Decision

`docs/adr/` holds one record per subject, `NNNN-<slug>.md`, numbered in
order and never reused. Each record states what holds today in five
parts: a title stating the subject as one sentence; a status line
(`Accepted <date>; revised <date>`); the context; the decision in full
sentences; and the consequences as bullets.

A decision belongs in a record when it is a fork with a real
alternative and reversing it costs work. Small tool picks go beside the
dependency in `Cargo.toml`. Research findings without a decision go in
`research/`.

When a decision changes, edit its record in the same commit as the code
and update the revised date. Keep rejected alternatives as short lines
with the evidence that settled them. Remove superseded text; `git log`
keeps the history. Keep each record under about 80 lines wrapped at 78
columns.

## Consequences

- Why `tx` works a given way takes one file, not a chain.
- Decision history stays in `git log -p` on each record.
- Records go stale unless updated in the same commit as the code.
