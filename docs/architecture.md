# Architecture

Several agents and a human review terminal need one current view of a
change.
`tx` keeps that view in a local daemon, a background process that owns the
staged text.
The CLI submits requests, while `tx watch` shows the resulting activity.
Closing a review terminal does not remove the daemon's staged work.

The implementation separates edit rules from sockets, filesystems, and
terminal rendering.
This design lets tests exercise rebasing, undo, and batches in memory.
It also lets people and agents use the same editing behavior through
different interfaces.

## Crate responsibilities

The Rust workspace divides these responsibilities across six crates.
The domain handles text and edit rules.
The application layer combines those rules into workspace operations.
The remaining crates connect the core to clients, storage, and the terminal.

| Crate | Responsibility |
| --- | --- |
| `tx-domain` | Buffers, line deltas, blocks, verification, protocol types. |
| `tx-lang` | Parser, canonical printer, and reference text for `tx exec`. |
| `tx-app` | Workspace use cases and the `FileStore` port. |
| `tx-daemon` | Unix sockets, persistence, client transport, event delivery. |
| `tx-tui` | The live `tx watch` view and editor handoff. |
| `tx-cli` | Argument parsing and application assembly. |

## Dependencies point toward the domain

`tx` uses a hexagonal architecture.
The core defines behavior and ports, which describe the external operations
that behavior needs.
Adapters provide those operations without making the edit rules depend on
a particular client or storage system.

![Outer layers depend on the domain, never the reverse.][dependencies]

The arrows show the main inward direction, not every crate dependency.
Outer layers can also use domain types directly.
`tx-domain` has no filesystem, network, or Tokio dependency.
`tx-app` remains synchronous and accesses files through its `FileStore`
port.

The daemon supplies `OsFileStore` for normal operation.
Tests can supply an in-memory implementation of the same port.
That substitution lets a test simulate a disk failure without changing the
workspace rules.
`just layers` checks the allowed crate dependencies in CI.

## Follow an edit request

Suppose an agent reads part of a file before replacing a function:

```sh
tx peek src/main.rs 1..40
```

The response gives the agent text, line numbers, and a buffer version.
The agent uses that version when it submits a `tx exec` request.
`tx-cli` parses the arguments and creates the protocol request.
The client transport connects to the workspace's Unix socket and starts
the daemon if needed.

The daemon locks the workspace before dispatching the request.
A long request, such as `find` or `commit`, holds that lock.
It delays all other requests until it ends.
`tx-app` loads the required buffers through `FileStore`.
`tx-domain` rebases the target coordinates and verifies the intended text.
An overlapping later edit causes a conflict instead of an overwrite.

The CLI sends the program as plain text.
`tx-app` parses it with `tx-lang` before it selects any line.
`tx-app` then stages all statements through the atomic batch.
A script that uses `tx batch` sends JSON ops to the same batch.

If the checks pass, `tx-app` accepts the transaction and updates workspace
state.
The daemon publishes events and schedules persistence.
The CLI prints the response, and a connected watch client receives the
activity.
The human can inspect the staged result before it reaches source files.

Agents can submit requests concurrently, but the workspace lock serializes
changes to shared state.
Version checks determine whether each request remains valid after earlier
requests.
The [buffer model](concepts.md) explains how coordinates change during
rebasing.

## Keep source writes explicit

The daemon owns live buffers in RAM.
An accepted edit changes those buffers, not the source files on disk.
`tx commit` writes selected dirty buffers to their source files.
This boundary lets the human or agent choose when builds see the change.

Export produces a patch artifact instead of applying the staged source
changes.
Editor handoff writes a temporary preview, and persistence writes a cache
database.
These operations do not apply staged content to its source files.
The [limits guide](limits.md) explains atomic per-file commits and external
writes.

## Persist state outside the workspace

The daemon saves buffers, transactions, metrics, and client state in SQLite
with write-ahead logging.
Persistence runs asynchronously, outside the request's main processing
path.
A successful edit response does not guarantee that its database write has
finished.
A `tx commit` reply is the exception: it comes after the write finishes.

With a nonempty `HOME`, the socket, database, and daemon stderr log use these
paths:

```text
~/.cache/tx/<root-hash>.sock
~/.cache/tx/<root-hash>.db
~/.cache/tx/<root-hash>.log
```

The hash identifies the canonical workspace path.
Without `HOME`, the daemon uses a `tx` directory under `XDG_RUNTIME_DIR`
when that variable has a nonempty value.
Otherwise, it uses the system temporary directory with a user-specific
subdirectory when it can identify the user.

A normal shutdown flushes pending state.
The next daemon loads saved state before serving requests.
An abrupt crash can lose recent changes that SQLite does not yet contain.
The [recovery guide](recovery.md) explains persistence warnings and ways to
preserve staged work.

## Match the client and the daemon version

A daemon can outlive an upgrade of the `tx` binary.
A daemon ignores request fields that it does not know.
Thus an old daemon can drop a guard field that a new client sends.

Each client therefore sends a `hello` request with its version first.
A daemon of the same version replies with exit code 0.
A daemon of another version replies with an error and stops.
The client then starts a new daemon once and sends its request again.
A daemon that does not know `hello` also replies with an error.
The client reports the mismatch and never stops that daemon.
Run `tx shutdown` to stop it.
Staged state survives, because a normal shutdown saves it.

## Recover a live client

A disconnected review terminal needs the current workspace state, not an
incomplete stream of later events.
Each event carries a sequence number.
The watch client first subscribes and receives the sequence at attachment.
It then requests a snapshot while buffering incoming events.

The snapshot supplies the workspace view and its sequence number.
The client discards buffered events at or below that number.
It applies only newer consecutive events after the snapshot.
This order covers changes that happen while the snapshot request runs.

A sequence gap, lost connection, or `EventsLost` frame starts recovery
again.
The client reconnects with bounded delays between failed attempts.
It restores the current workspace view instead of replaying every missed
event.
If a subscriber falls behind, the daemon closes only that subscription.
Other clients stay connected.

Named sessions also restore saved view state when a view reopens.
The daemon stores session data as opaque JSON and does not interpret
TUI-specific types.
The domain and application layers contain no TUI presentation types.
Other clients can use the same snapshot and session contract without
moving their rendering into the daemon.

## Explore the source

Start with the [domain implementation][domain] for buffer and edit rules.
Read the [workspace use cases][app] to see how operations combine those
rules through `FileStore`.
The [daemon and storage code][daemon] connects requests, events, and
persistence.

The [terminal interface][tui] contains the live review view and editor
handoff.
The [CLI entry point][cli] connects command-line arguments to those
services.
Use these boundaries when investigating behavior so a client change does
not require changes to the edit rules.

[dependencies]: images/dependency-direction.svg
[domain]: https://github.com/janbjorge/tx/tree/main/crates/tx-domain/src
[app]: https://github.com/janbjorge/tx/tree/main/crates/tx-app/src
[daemon]: https://github.com/janbjorge/tx/tree/main/crates/tx-daemon/src
[tui]: https://github.com/janbjorge/tx/tree/main/crates/tx-tui/src
[cli]: https://github.com/janbjorge/tx/blob/main/crates/tx-cli/src/main.rs
