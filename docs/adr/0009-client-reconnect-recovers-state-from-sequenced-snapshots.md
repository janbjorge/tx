# ADR-0009: Client reconnect recovers state from sequenced snapshots

Status: Accepted 2026-12-09

## Context

`tx watch` is a client that subscribes to the local daemon over a Unix
socket. Previously, it loaded `Log` and `Stats` before subscribing, ignored
broadcast channel lag, and kept all UI state in client memory. When a
terminal closed, the daemon restarted, or an event burst overflowed the
broadcast buffer, the client lost events and reset its view.

Terminal multiplexers such as Herdr solve reconnect recovery in two ways.
One pattern renders the TUI on a headless server and streams frames to thin
clients. The second pattern exposes a subscribe-first API with explicit
`events_lost` signals and authoritative state snapshots.

## Decision

The daemon owns workspace observation state and opaque client session blobs.
Clients render their own UI and recover state through sequenced snapshots.

1. `Workspace` in `tx-app` tracks a monotonic `state_seq`, the latest focus
   event, and a bounded list of recent conflicts. Every emitted event
   advances `state_seq` by one.
2. `tx-daemon` broadcasts each event inside `StreamFrame::Event { seq,
   event }` while holding the workspace lock. A new subscriber receives
   `StreamFrame::SubscriptionStarted { seq }` for the sequence active when
   it attached.
3. When a subscriber falls behind the broadcast buffer, the daemon sends
   `StreamFrame::EventsLost { missed }` and closes only that subscription
   connection. Other clients stay connected.
4. `Request::Snapshot` returns a `WorkspaceView` with `state_seq`,
   transactions, modified file summaries, metrics, recent focus, recent
   conflicts, and optional opaque `client_state` JSON for a session key.
5. `Request::PutClientState` stores an opaque JSON blob per session key in
   daemon memory and SQLite. `tx-domain` and `tx-app` remain free of UI
   types (ADR-0006).
6. A client recovers in strict order. First, it subscribes, waits for
   `SubscriptionStarted`, and requests `Snapshot` while buffering incoming
   frames. Next, it replaces its local cache, drops buffered frames with
   `seq <= state_seq`, and applies newer consecutive frames. On `EventsLost`,
   a sequence gap, or EOF, the client restarts this loop with bounded
   backoff.
7. The daemon ignores `SIGHUP` so closing a launching shell does not stop
   it. On `SIGTERM` or `SIGINT`, it flushes SQLite and unlinks its socket
   before exit.

Rejected alternatives:

- Server-rendered virtual `ratatui` frames: `tx` manages no PTYs, and
  putting rendering in `tx-daemon` breaks ADR-0006. Client-side rendering
  also lets multiple panes watch one repository at different terminal sizes
  and filters.
- Typed TUI state in `tx-domain` or `tx-app`: leaks presentation details
  into the core domain. It also forces core changes whenever a client adds a
  view mode or scroll offset.
- Replaying missed events from durable event logs: adds unbounded storage
  for transient stream history when current state snapshots are small and
  authoritative.

## Consequences

- Closing `tx watch`, dropping a remote shell, or restarting the daemon
  restores the exact workspace view and client UI session on reconnect.
- Subscribers never silently miss edits under heavy parallel agent bursts.
- `tx-domain` and `tx-app` stay synchronous, pure of I/O, and independent
  of TUI presentation types.
- Future clients (editor plugins, web UIs, or MCP adapters) can reuse the
  same snapshot and opaque session contract.
