# Architecture

The architecture keeps edit rules independent of sockets, filesystems,
and terminal rendering.
This separation makes rebasing, undo, and batch behavior testable in
memory.

`tx` uses a hexagonal architecture.
The core defines behavior and ports.
Outer adapters connect that behavior to the operating system.

## Five crates, separate responsibilities

| Crate | Responsibility |
| --- | --- |
| `tx-domain` | Buffers, line deltas, blocks, verification, protocol types. |
| `tx-app` | Workspace use cases and the `FileStore` port. |
| `tx-daemon` | Unix sockets, persistence, client transport, event delivery. |
| `tx-tui` | The live `tx watch` view and editor handoff. |
| `tx-cli` | Argument parsing and application assembly. |

The dependency direction is inward:

```text
tx-cli
  +-- tx-tui
  |     +-- tx-daemon
  |     +-- tx-domain
  +-- tx-daemon
  |     +-- tx-app
  |     |     +-- tx-domain
  |     +-- tx-domain
  +-- tx-domain
```

`tx-domain` has no filesystem, network, or Tokio dependency.
`tx-app` remains synchronous and accesses files through `FileStore`.
The outer layer supplies `OsFileStore` for normal operation.
Tests can supply an in-memory implementation.

The [crate boundary decision][layers] defines the allowed dependencies.
`just layers` checks them in CI.

## Follow an edit request

1. `tx-cli` parses arguments and creates a protocol request.
2. The client transport connects to the workspace's Unix socket.
3. If necessary, the client starts the daemon.
4. The daemon locks the workspace and dispatches the request.
5. `tx-app` loads buffers through `FileStore`.
6. `tx-domain` rebases and verifies the edit target.
7. `tx-app` accepts the transaction and updates workspace state.
8. The daemon publishes events and schedules persistence.
9. The client prints the response.

The workspace lock serializes changes to shared state.
Agents can submit requests concurrently.
Version checks determine whether each request remains valid.

## Keep source writes explicit

The daemon owns live buffers in RAM.
An edit does not write those buffers over source files.
Only commit performs those source writes.

Export writes a separate patch artifact.
Editor handoff writes a temporary preview.
Persistence writes a cache database.
These writes do not replace the staged source files.

See the [commit and export decision][disk].

## Persist state outside the workspace

The daemon saves buffers, transactions, metrics, and client state in
SQLite with write-ahead logging.
Persistence is asynchronous.
A successful edit response does not guarantee that its database write
is complete.

With `HOME` set, the socket and database use these paths:

```text
~/.cache/tx/<root-hash>.sock
~/.cache/tx/<root-hash>.db
```

The hash identifies the canonical workspace path.
Without `HOME`, the daemon uses `XDG_RUNTIME_DIR` or the temporary
directory.

A normal shutdown flushes pending state.
An abrupt crash can lose recent unflushed changes.

## Recover a live client

Events carry sequence numbers.
A watch client subscribes before it requests a snapshot.
It then applies only newer consecutive events.

A sequence gap or lost connection starts recovery again.
The snapshot restores the authoritative workspace view.
Named sessions also restore saved view state.

The daemon stores session data as opaque JSON.
It does not depend on TUI-specific types.
See the [client recovery decision][reconnect].

## Explore the source

- [Domain implementation][domain]
- [Workspace use cases][app]
- [Daemon and storage][daemon]
- [Terminal interface][tui]
- [CLI entry point][cli]

[layers]: adr/0006-crates-depend-inward-around-a-synchronous-domain.md
[disk]: adr/0005-disk-stays-untouched-until-commit-or-patch-export.md
[reconnect]: adr/0009-client-reconnect-recovers-state-from-sequenced-snapshots.md
[domain]: https://github.com/janbjorge/tx/tree/main/crates/tx-domain/src
[app]: https://github.com/janbjorge/tx/tree/main/crates/tx-app/src
[daemon]: https://github.com/janbjorge/tx/tree/main/crates/tx-daemon/src
[tui]: https://github.com/janbjorge/tx/tree/main/crates/tx-tui/src
[cli]: https://github.com/janbjorge/tx/blob/main/crates/tx-cli/src/main.rs
