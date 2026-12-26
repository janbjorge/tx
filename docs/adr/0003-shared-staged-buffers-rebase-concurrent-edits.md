# ADR-0003: Shared staged buffers rebase concurrent edits

Status: Accepted 2026-12-09; revised 2026-12-24

## Context

Concurrent agents need a shared view of staged edits. Direct disk writes
can overwrite another agent's changes.
A separate Git worktree for each agent needs more disk space and can
duplicate build artifacts. Full CRDT databases, such as Zed's DeltaDB,
add storage and synchronization complexity for distributed collaboration.
A local CLI does not need that distributed model.

## Decision

Each workspace root has one set of staged buffers. They live in the
state database `.tx/state.db` of that root (ADR-0012). Each `tx`
command runs its request in its own process. A request that can write
opens a write transaction with `BEGIN IMMEDIATE`, loads the state, and
applies the change. It then saves the change and commits. The write lock
serializes concurrent writers. A request that never writes opens a
deferred read transaction. It does not wait for the write lock. An
error in a request rolls back all its writes.

Each buffer tracks a monotonic `version` and a history of
`LineDelta` records. Each record contains `version`, `start`, `old_len`,
`new_len`, `actor`, and `tx_id`.
A commit keeps only the newest 256 committed records.
Edit programs name no version (ADR-0011). Quoted lines must match the
buffer. For a `start` and `end` span, `tx` also checks the deltas of other
actors since the last read of this actor:

- Deltas strictly above the span shift it.
- Deltas strictly below the span cause no shift.
- Overlapping deltas reject the edit with exit code 4 (`CONFLICT`).
  The response includes the current viewport and conflicting `tx_id`.

The edits of one program run from the bottom of a file to its top. No edit
moves the lines of a later one, so `tx` never rebases an edit forward.

A multi-file program runs against a staged clone of the affected buffers.
It applies all changes to the clone atomically. A failed call
leaves every buffer unchanged. A request saves focus (`peek`), applied
transactions, reverts, and conflicts as numbered events in its write
transaction (ADR-0009).

Rejected alternatives:

- Direct disk edits with file locks provide no conflict check, staged
  undo, or live focus visibility.
- A Git worktree for each agent increases disk and build-cache use.
  It also needs a checkout and a Git index for each agent.
- A CRDT DAG (Eg-walker / DeltaDB) adds distributed collaboration
  complexity. Quoted text finds its lines again after an edit of another
  agent, and `LineDelta` records show an overlap.
- A local daemon that holds the buffers in RAM was the design until
  2026-12-11. It needed a socket, a spawn, and a version handshake. It
  could outlive an upgrade of the binary. An abrupt crash could lose
  writes that it had not yet flushed.

## Consequences

- Concurrent agents can share a workspace and file. Overlapping stale
  edits cause conflicts instead of silently overwriting staged changes.
- Edits of other lines need no retry, also when the lines moved.
- `tx undo` reverts the latest staged transaction of its actor, or the ones
  that its IDs name: all of them, newest first, or none. It refuses if a
  newer transaction that stays edits one of the same files, because the
  inverse edits hold line numbers. Until 2026-12-23 any newer staged
  transaction blocked it, also in another file.
  It applies inverse edits to the buffers; it is not a constant-time
  operation.
- A request that replies has saved its change. A crash loses only the
  request that was running. Source files stay unchanged (ADR-0005).
- A long request, such as `find` or `commit`, delays all other writers.
