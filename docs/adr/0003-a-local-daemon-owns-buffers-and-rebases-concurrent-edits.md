# ADR-0003: A local daemon owns buffers and rebases concurrent edits

Status: Accepted 2026-12-09; revised 2026-12-10

## Context

Concurrent agents need a shared view of staged edits. Direct disk writes
can overwrite another agent's changes and invalidate its line numbers.
A separate Git worktree for each agent needs more disk space and can
duplicate build artifacts. Full CRDT databases, such as Zed's DeltaDB,
add storage and synchronization complexity for distributed collaboration.
A local CLI does not need that distributed model.

## Decision

One local daemon owns the open buffers in RAM for each canonical
workspace root. The root defaults to the current directory; `--root`
selects another directory. `tx` does not automatically find a Git root.
The CLI starts the daemon when a command first needs it.

Clients use a Unix domain socket, normally
`~/.cache/tx/<root-hash>.sock`. The hash identifies the canonical root.
Each buffer tracks a monotonic `version` and a history of
`LineDelta` records. Each record contains `version`, `start`, `old_len`,
`new_len`, `actor`, and `tx_id`.
A commit keeps only the newest 256 committed records.
An edit that names an older version is a `CONFLICT`.

For an edit with an older `base_version`, the daemon checks later deltas:

- Deltas strictly above the target shift `start` and `end`.
- Deltas strictly below the target cause no shift.
- Overlapping deltas reject the edit with exit code 2 (`CONFLICT`).
  The response includes the current viewport and conflicting `tx_id`.

A multi-file program runs against a staged clone of the affected buffers.
It applies all changes to RAM atomically. A failed statement leaves every
buffer unchanged. The daemon broadcasts focus (`peek`), applied
transactions, reverts, and conflicts through an in-memory event bus.

The daemon persists state asynchronously to a SQLite WAL database,
normally `~/.cache/tx/<root-hash>.db`. This state includes staged edits,
logs, and metrics. Normal shutdown flushes pending writes. An abrupt
crash can lose unflushed changes.

Rejected alternatives:

- Direct disk edits with file locks provide no line rebasing, staged
  undo, or live focus visibility.
- A Git worktree for each agent increases disk and build-cache use.
- A CRDT DAG (Eg-walker / DeltaDB) adds distributed collaboration
  complexity. `LineDelta` rebasing handles non-overlapping local edits.

## Consequences

- Concurrent agents can share a workspace and file. Overlapping stale
  edits cause conflicts instead of silently overwriting staged changes.
- Non-overlapping edits can rebase without a retry for shifted lines.
  Anchor checks and other validation still apply.
- `tx undo` reverts only the latest staged transaction.
  It applies inverse edits in RAM; it is not a constant-time operation.
- A daemon restart restores persisted state without replacing source
  files. Unflushed changes do not have this guarantee.
