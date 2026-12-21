# Architecture

Several agents and a human review terminal need one current view of a
change.
`tx` keeps that view in one SQLite file in the workspace, `.tx/state.db`.
Each `tx` command loads the staged text from that file and saves its
change.
The CLI submits requests, while `tx watch` shows the resulting activity.
Closing a review terminal does not remove the staged work.

The implementation separates edit rules from storage, filesystems, and
terminal rendering.
This design lets tests exercise rebasing, undo, and programs in memory.
It also lets people and agents use the same editing behavior through
different interfaces.

## Crate responsibilities

The Rust workspace divides these responsibilities across eight crates.
The domain handles text and edit rules.
The application layer combines those rules into workspace operations.
The remaining crates connect the core to clients, storage, the terminal,
and the sandbox for `tx run`.

| Crate | Responsibility |
| --- | --- |
| `tx-domain` | Buffers, line deltas, blocks, verification, protocol types. |
| `tx-lang` | Parser, canonical printer, and reference text for `tx exec`. |
| `tx-app` | Workspace use cases and the `FileStore` and `Store` ports. |
| `tx-store-sqlite` | The SQLite adapter for the `Store` port. |
| `tx-local` | Workspace root, `tx init`, and the in-process request path. |
| `tx-tui` | The live `tx watch` view. |
| `tx-sandbox` | The sandbox backends and process supervisor for `tx run`. |
| `tx-cli` | Argument parsing and application assembly. |

## Dependencies point toward the domain

`tx` uses a hexagonal architecture.
The core defines behavior and ports, which describe the external operations
that behavior needs.
Adapters provide those operations without making the edit rules depend on
a particular client or storage system.

![Crates depend inward toward tx-domain and tx-lang.][dependencies]

The arrows show the main inward direction, not every crate dependency.
Outer layers can also use `tx-domain` types directly.
`tx-domain` and `tx-lang` have no filesystem, network, or Tokio
dependency.
`tx-app` remains synchronous and accesses files through its `FileStore`
port.

`tx-local` supplies `OsFileStore` for normal operation.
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
`tx-local` runs the request in the same process.
It opens the workspace state database and starts a transaction.
A request that can write starts a write transaction.
That transaction locks the workspace until the request ends.
A long request, such as `commit`, delays all other writers.
A request that never writes, such as `status` or `log`, starts a read
transaction. It does not wait for the write lock.
`find` also starts in a read transaction. It takes the write lock only
when it has a read to save. If another request saved state after the
read, `find` runs again in the write transaction.
A reload that drops a buffer saves an `Action` event.
The event moves the state, so a `find` that read the old buffer runs
again.
`tx-app` loads the required buffers through `FileStore`.
`tx-domain` rebases the target coordinates and verifies the intended text.
An overlapping later edit causes a conflict instead of an overwrite.

The CLI sends the program as plain text.
`tx-app` parses it with `tx-lang` before it selects any line.
`tx-app` then stages all statements as one atomic transaction.

If the checks pass, `tx-app` accepts the transaction and updates workspace
state.
`tx-app` saves the change and its events to SQLite, and the transaction
commits.
The CLI then prints the response.
A running `tx watch` reads the new events at its next poll and shows them.
The human can inspect the staged result before it reaches source files.

Agents can submit requests concurrently, but the database write lock
serializes changes to shared state.
Version checks determine whether each request remains valid after earlier
requests.
The [buffer model](concepts.md) explains how coordinates change during
rebasing.

## Keep source writes explicit

The state database holds the live buffers.
An accepted edit changes those buffers, not the source files on disk.
`tx commit` writes selected dirty buffers to their source files.
This boundary lets the human or agent choose when builds see the change.

Each request writes the state database and leaves the source files
unchanged.
The [limits guide](limits.md) explains atomic per-file commits and external
writes.

## Keep state in the workspace

`tx` saves buffers, transactions, events, and client state in SQLite
with write-ahead logging.
The database is `.tx/state.db` in the workspace root.
`tx init` creates the `.tx/` directory with a `.gitignore` file, so Git
ignores the state.
Each request loads that state and saves its change before it replies.

A `tx` command finds the root as Git finds `.git`.
The root is the nearest directory at or above the current directory with
a `.tx/` directory.
`--root` or `TX_ROOT` names the root instead.
That directory must have a `.tx/` directory.
A nested `.tx/` directory starts a separate workspace.
Commands refuse paths inside `.tx/`.

The database records its schema version.
A newer `tx` migrates an older database when it opens it.
An older `tx` refuses a database from a newer `tx`.

An abrupt crash loses only the request that was running.
The [recovery guide](recovery.md) explains failed saves and ways to
preserve staged work.

## Recover a live client

A review terminal needs the complete current workspace state.
A stream of later events alone does not give it.
Each request saves its events with sequence numbers in the database.
The watch client first loads a snapshot.
The snapshot supplies the workspace view and its sequence number.
Every 100 ms, the client reads the events after that number and applies
them in order.
The client keeps one database connection open.
It skips the read while no other connection has committed.

The database keeps only the newest 1000 events.
A missing number tells the client that it missed events.
The client then loads a new snapshot instead of replaying every missed
event.
After a failed read, the client also loads a new snapshot at the next
poll.

Named sessions also restore saved view state when a view reopens.
The database stores session data as opaque JSON and does not interpret
TUI-specific types.
The domain and application layers contain no TUI presentation types.
Other clients can use the same snapshot and session contract with their
own rendering.

## Explore the source

Start with the [domain implementation][domain] for buffer and edit rules.
Read the [workspace use cases][app] to see how operations combine those
rules through `FileStore`.
The [local runner][local] finds the root and runs each request.
The [SQLite store][store] saves the state and events.

The [terminal interface][tui] contains the live review view.
The [CLI entry point][cli] connects command-line arguments to those
services.
Use these boundaries when you investigate behavior, so a client change
does not require changes to the edit rules.

[dependencies]: images/dependency-direction.svg
[domain]: https://github.com/janbjorge/tx/tree/main/crates/tx-domain/src
[app]: https://github.com/janbjorge/tx/tree/main/crates/tx-app/src
[local]: https://github.com/janbjorge/tx/tree/main/crates/tx-local/src
[store]: https://github.com/janbjorge/tx/tree/main/crates/tx-store-sqlite/src
[tui]: https://github.com/janbjorge/tx/tree/main/crates/tx-tui/src
[cli]: https://github.com/janbjorge/tx/blob/main/crates/tx-cli/src/main.rs
