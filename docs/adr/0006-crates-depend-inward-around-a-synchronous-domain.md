# ADR-0006: Crates depend inward around a synchronous domain

Status: Accepted 2026-12-09; revised 2026-12-17

## Context

Rebasing and undo need tests that do not require files or live sockets.
A single crate can mix buffer calculations, filesystem I/O, socket
handling, and TUI rendering. That structure lets domain logic depend
directly on the filesystem or async runtime.

## Decision

`tx` uses a Cargo workspace with hexagonal crate layers. Business logic
depends inward on domain types and ports, not on transport or rendering.
The crates have these responsibilities:

- `tx-domain` contains the pure, synchronous domain with no I/O.
  It owns `Buffer`, `LineDelta`, `BlockKind`, verified span rebasing,
  checksum matching, and protocol types. It never imports `std::fs`,
  `std::net`, or `tokio`.
- `tx-lang` contains the syntax tree, parser, canonical printer, and
  reference text for the `tx exec` notation (ADR-0011). It is pure and
  synchronous, with no I/O and no dependencies, not even on other
  workspace crates.
- `tx-app` provides synchronous workspace use cases: `Workspace`, atomic
  `exec`, `undo`, `commit`, and `run`. Its business logic
  depends on `tx-domain`, `tx-lang`, and ports. `FileStore` reads
  and writes source files. `OsFileStore` implements it for production.
  An in-memory fake supports unit tests. `Store` loads and saves the
  workspace state in transactions.
  The `run` use case defines ports for the view, the command, and
  Git (ADR-0013).
- `tx-store-sqlite` implements the `Store` port with SQLite and owns
  the schema migrations. It depends on `tx-app` and `tx-domain`.
- `tx-run` implements the ports of the `run` use case with `bwrap`
  on Linux, `clonefile` on macOS, and Git plumbing. It depends on
  `tx-app` and `tx-domain`.
- `tx-local` runs each request in the `tx` process. It resolves the
  workspace root, runs `tx init`, and calls `tx-app` with the SQLite
  store. It depends on `tx-app`, `tx-domain`, and `tx-store-sqlite`.
- `tx-tui` provides the `ratatui` live watch TUI. It depends on
  `tx-domain` and `tx-local`.
- `tx-cli` provides the thin `tx` binary composition root. It runs each
  request through `tx-local`, and `tx run` through `tx-run`. It takes
  the help text of `tx exec` from `tx-app`.

`scripts/check_layers.py` checks this dependency graph in CI through
`just layers`.

Rejected alternatives:

- A single crate with modules does not enforce dependency boundaries.
  Rust visibility alone cannot prevent internal modules from importing
  `tokio` or `std::fs`.

## Consequences

- Domain and application behavior can use in-memory unit and concurrency
  tests without files.
- A future MCP adapter can depend on `tx-local` without changing the
  domain or workspace use cases.
- Shared types must keep `tx-domain` free of transport implementation
  details.
