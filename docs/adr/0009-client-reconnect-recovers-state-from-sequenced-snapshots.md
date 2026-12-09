# ADR-0009: Client reconnect recovers state from sequenced snapshots

Status: Accepted 2026-12-09; revised 2026-12-09

## Context

Clients need a complete workspace view after disconnects or missed events.
Previously, `tx watch` loaded `Log` and `Stats` before subscribing to the
daemon's Unix socket event stream. It ignored broadcast channel lag and
kept UI state only in client memory. Terminal closure, daemon restart,
or broadcast overflow could lose events or reset the view.

Terminal multiplexers such as Herdr show two recovery patterns.
A headless server can render a TUI and stream frames to thin clients.
Alternatively, a subscribe-first API can report `events_lost` and provide
complete state snapshots.

## Decision

The daemon owns workspace observation state and opaque client sessions.
Clients render their own UI and recover through sequenced snapshots.

1. `Workspace` in `tx-app` tracks a monotonic `state_seq`, the latest
   focus event, and a bounded list of recent conflicts. Each emitted
   event advances `state_seq` by one.
2. `tx-daemon` broadcasts events as `StreamFrame::Event { seq, event }`
   while holding the workspace lock. A new subscriber receives
   `StreamFrame::SubscriptionStarted { seq }`. This frame reports the
   sequence at attachment.
3. If a subscriber falls behind, the daemon sends
   `StreamFrame::EventsLost { missed }`. It closes only that subscription
   connection. Other clients stay connected.
4. `Request::Snapshot` returns a `WorkspaceView` with `state_seq` and
   transactions. The view also contains modified file summaries, metrics,
   recent focus, and recent conflicts. A session key can select optional
   opaque `client_state` JSON.
5. `Request::PutClientState` stores opaque JSON per session key in
   `DaemonState.client_sessions`. `tx-daemon` owns this map and persists
   it asynchronously to SQLite. `Workspace` does not own client sessions.
   `tx-domain` and `tx-app` contain no UI presentation types (ADR-0006).
6. A recovering client subscribes and waits for `SubscriptionStarted`.
   It requests `Snapshot` while buffering incoming frames. It replaces
   its local cache from the snapshot. It drops buffered frames with
   `seq <= state_seq`. It applies newer consecutive frames.
   On `EventsLost`, a sequence gap, or EOF, it restarts this sequence
   with bounded backoff.
7. The daemon ignores `SIGHUP` so closing its launching shell does not
   stop it. On `SIGTERM` or `SIGINT`, it flushes SQLite and removes its
   socket before exit.

Rejected alternatives:

- Server-rendered virtual `ratatui` frames put rendering in `tx-daemon`,
  which breaks ADR-0006. `tx` manages no PTYs. Client rendering also lets
  panes watch one workspace with different terminal sizes and filters.
- Typed TUI state in `tx-domain` or `tx-app` introduces presentation
  details into the core. New view modes or scroll settings would then
  require core changes.
- Durable replay of all missed events requires a stream history retention
  policy. Complete current snapshots avoid retaining transient events
  indefinitely for disconnected clients.

## Consequences

- Reconnect restores current workspace state and the last saved client
  session. An abrupt daemon crash can lose unflushed state (ADR-0003).
- Clients detect missed stream events through lag signals and sequence
  gaps, then recover from snapshots.
- `tx-domain` remains synchronous and free of I/O. `tx-app` remains
  synchronous and uses the `FileStore` port for filesystem access.
  Neither crate depends on TUI presentation types.
- Editor plugins, web UIs, and MCP adapters can reuse the snapshot and
  opaque session contract.
