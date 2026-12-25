# ADR-0009: Client reconnect recovers state from sequenced snapshots

Status: Accepted 2026-12-09; revised 2026-12-25

## Context

Clients need a complete workspace view after missed events or a restart.
`tx watch` runs in its own process, apart from the commands that change
the state. It must show their events soon after they happen. It must
recover when the store no longer has some events.

Terminal multiplexers such as Herdr show two recovery patterns.
A headless server can render a TUI and stream frames to thin clients.
Alternatively, a subscribe-first API can report `events_lost` and provide
complete state snapshots.

## Decision

The state database owns workspace observation state. Clients render their
own UI and recover through sequenced snapshots.

1. `Workspace` in `tx-app` tracks a monotonic `state_seq`. Each
   emitted event advances it by one. The store keeps it in a counter, so
   a number never comes back after the cap drops its event.
2. A request saves its events with their sequence numbers through
   `Store::append_events`, in the write transaction of its state change.
   `tx-store-sqlite` keeps the newest 1000 events (`EVENT_LIMIT`).
3. `SqliteStore::stamped_events_after(seq)` returns the stored events
   after `seq`, oldest first. Each event has its save time. A missing
   number means that the cap dropped events the reader has not seen.
   The store then reports a gap. `tx watch` reads it through
   `tx-local`, so the `Store` port has no such method.
4. `Request::Snapshot` returns a `WorkspaceView` with `state_seq` and
   the newest transactions. Focus and conflicts reach a client only as
   events. `tx-domain` and `tx-app` contain no UI presentation types
   (ADR-0006).
5. `tx watch` loads a snapshot first. Every 100 ms, it reads the events
   after the `state_seq` that it shows and applies them in order.
   It keeps one connection open. While `PRAGMA data_version` stays the
   same, no other connection has committed, so it skips the read.
   After a gap or a failed read, it loads a complete snapshot instead.
   The view then keeps its selection, search, and filters.
6. A focus event names a file, its lines, and its version, but holds no
   text. `Request::Show` gives the current text of those lines and its
   version. It records no read and no event. A stored copy would turn the
   event log into a copy of the source tree.

Rejected alternatives:

- Server-rendered virtual `ratatui` frames need a process that renders
  for the clients. `tx` has no such process and manages no PTYs. Client
  rendering also lets panes watch one workspace with different terminal
  sizes and filters.
- Typed TUI state in `tx-domain` or `tx-app` introduces presentation
  details into the core. New view modes or scroll settings would then
  require core changes.
- Durable replay of all missed events requires a stream history retention
  policy. Complete current snapshots avoid retaining transient events
  indefinitely for disconnected clients.
- A daemon that pushed events through a Unix socket was the design until
  2026-12-11. It needed a subscribe handshake, lag signals, and a
  running process. Polling one table needs none of them (ADR-0012).
- Saved view state per named client session was the design until
  2026-12-24. It needed a table, a request, a size limit, and a retry
  timer, only to restore a selection that a key press restores.

## Consequences

- A reopened view shows the current workspace state and starts at the
  newest transaction.
- A watcher shows a change from another process within about one poll
  interval.
- Clients detect missed events through sequence gaps, then recover from
  snapshots.
- `tx-domain` remains synchronous and free of I/O. `tx-app` remains
  synchronous and uses the `FileStore` port for filesystem access.
  Neither crate depends on TUI presentation types.
- Editor plugins, web UIs, and MCP adapters can reuse the snapshot
  contract.
