# ADR-0003: A local daemon owns buffers and rebases concurrent edits

Status: Accepted 2026-12-09 (revised 2026-12-09)

## Context

When multiple agents edit files on disk directly, they race on writes,
clobber each other's changes, and invalidate each other's line numbers.
Spinning up one Git worktree per subagent wastes disk space and
duplicates build artifacts. Full CRDT databases (such as Zed's DeltaDB)
solve distributed collaboration, but add heavy storage and sync
complexity that a local CLI tool does not need.

## Decision

One resident local daemon per repository owns all open file buffers in
RAM over a Unix domain socket (`~/.cache/tx/<repo-hash>.sock`). The CLI
auto-spawns the daemon on the first command.

Each buffer tracks a monotonic `version` and an append-only list of
`LineDelta` records (`version`, `start`, `old_len`, `new_len`, `actor`,
`tx_id`). When an edit arrives referencing an older `base_version`, the
daemon walks later deltas:

- Deltas strictly above the target shift `start` and `end`.
- Deltas strictly below cause no shift.
- Overlapping deltas reject the edit with exit code 2 (`CONFLICT`) and
  return the current viewport and conflicting `tx_id`.

Multi-file `batch` calls execute against a staged clone of affected
buffers and commit to RAM atomically, so partial failures leave every
buffer unchanged. The daemon broadcasts every focus (`peek`), applied
transaction, revert, and conflict on an in-memory event bus.

Rejected alternatives:

- Direct disk edits with file locks: no line rebasing, no staged undo,
  and no live focus visibility.
- Git worktree per agent: heavy disk and build-cache overhead.
- CRDT DAG (Eg-walker / DeltaDB): unnecessary for single-host local
  agents; `LineDelta` rebasing covers non-overlapping concurrency in
  under 100 lines of code.

## Consequences

- 100 subagents can edit the same repository and the same file in
  parallel without silent overwrites.
- Non-overlapping concurrent edits succeed with zero retries.
- Undo of staged transactions is O(1) in RAM.
- State stays in daemon RAM for fast reads and edits, and persists
  asynchronously to a per-repo SQLite WAL database
  (`~/.cache/tx/<repo-hash>.db`) so staged edits, logs, and metrics
  survive daemon restarts without touching the working tree.
