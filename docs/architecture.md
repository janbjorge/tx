# Architecture

`tx` keeps one shared view of a change for agents and a human reviewer.
Edit rules stay apart from storage and display, so tests run conflict checks,
undo, and programs in memory.

## Crate responsibilities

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

The core defines behavior and ports, the external operations it needs.
Adapters supply them (hexagonal design).
`tx-domain` and `tx-lang` use no filesystem, network, or Tokio code.
`tx-app` reaches files only through its `FileStore` port.
Tests can therefore simulate a disk failure with an in-memory store.
`just layers` checks these rules in CI.

![Crates depend inward toward tx-domain and tx-lang.][dependencies]

The arrows show the main direction, not every dependency.

## Follow an edit request

An agent reads part of a file and gets text, line numbers, and a version:

```sh
tx peek src/main.rs 1..40
```

The agent quotes lines from that read in a `tx exec` program. Then `tx` does
these steps:

1. `tx-cli` builds the request. `tx-local` runs it in the same process.
2. `tx-app` parses the program with `tx-lang` before it selects any line.
3. `tx-app` finds the quoted lines in the buffer. For a `start` and `end`
   span, `tx-domain` also checks for later edits by other agents.
4. If all checks pass, `tx-app` stages every call as one transaction
   and saves it to SQLite.

A running `tx watch` shows the new events at its next poll.
The [buffer model](concepts.md) explains the edit checks and why an accepted edit
leaves the source files unchanged.

## Keep state in the workspace

`tx` saves buffers, transactions, events, and client state in
`.tx/state.db`, one SQLite file.
Each request saves its change before it replies, so closing a terminal loses
nothing.
`tx init` adds a `.gitignore` to `.tx/`, so Git ignores the state.
[Global options](commands.md#global-options) explain how `tx` finds the
workspace root.
The [recovery guide](recovery.md) explains failed saves and a crash during
a save.

## Recover a live client

A review terminal needs the full state, not only later events.
`tx watch` loads a snapshot with a sequence number.
Every 100 ms it reads the events after that number and applies them in order.

The database keeps the newest 1000 events.
A gap in the numbers means missed events. The client then loads a new
snapshot.
Named sessions also restore saved view state.
Other clients can use the same snapshot and session contract.

## Explore the source

Read the source here: [domain][domain], [use cases][app], [local
runner][local], [SQLite store][store], [TUI][tui], [CLI][cli].

[dependencies]: images/dependency-direction.svg
[domain]: https://github.com/janbjorge/tx/tree/main/crates/tx-domain/src
[app]: https://github.com/janbjorge/tx/tree/main/crates/tx-app/src
[local]: https://github.com/janbjorge/tx/tree/main/crates/tx-local/src
[store]: https://github.com/janbjorge/tx/tree/main/crates/tx-store-sqlite/src
[tui]: https://github.com/janbjorge/tx/tree/main/crates/tx-tui/src
[cli]: https://github.com/janbjorge/tx/blob/main/crates/tx-cli/src/main.rs
