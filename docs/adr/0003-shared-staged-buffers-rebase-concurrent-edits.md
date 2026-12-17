# ADR-0003: Shared staged buffers rebase concurrent edits

Status: Accepted 2026-12-09; revised 2026-12-17

## Context

Concurrent agents need a shared view of staged edits. Direct disk writes
can overwrite another agent's changes and invalidate its line numbers.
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
An edit that names an older version is a `CONFLICT`.

For an edit with an older `base_version`, `tx` checks later deltas:

- Deltas strictly above the target shift `start` and `end`.
- Deltas strictly below the target cause no shift.
- Overlapping deltas reject the edit with exit code 2 (`CONFLICT`).
  The response includes the current viewport and conflicting `tx_id`.

A multi-file program runs against a staged clone of the affected buffers.
It applies all changes to the clone atomically. A failed statement
leaves every buffer unchanged. A request saves focus (`peek`), applied
transactions, reverts, and conflicts as numbered events in its write
transaction (ADR-0009).

Rejected alternatives:

- Direct disk edits with file locks provide no line rebasing, staged
  undo, or live focus visibility.
- A Git worktree for each agent increases disk and build-cache use.
  It also needs a checkout and a Git index for each agent. For
  builds, `tx run` gives each agent a view instead (ADR-0013).
- A CRDT DAG (Eg-walker / DeltaDB) adds distributed collaboration
  complexity. `LineDelta` rebasing handles non-overlapping local edits.
- A local daemon that holds the buffers in RAM was the design until
  2026-12-11. It needed a socket, a spawn, and a version handshake. It
  could outlive an upgrade of the binary. An abrupt crash could lose
  writes that it had not yet flushed.

## Consequences

- Concurrent agents can share a workspace and file. Overlapping stale
  edits cause conflicts instead of silently overwriting staged changes.
- Non-overlapping edits can rebase without a retry for shifted lines.
  Anchor checks and other validation still apply.
- `tx undo` reverts only the latest staged transaction.
  It applies inverse edits to the buffers; it is not a constant-time
  operation.
- A request that replies has saved its change. A crash loses only the
  request that was running. Source files stay unchanged (ADR-0005).
- A long request, such as `find` or `commit`, delays all other writers.
