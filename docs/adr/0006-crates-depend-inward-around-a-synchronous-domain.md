# ADR-0006: Crates depend inward around a synchronous domain

Status: Accepted 2026-12-09

## Context

Putting buffer math, filesystem I/O, Unix socket handling, and TUI
rendering into one crate lets domain logic reach the filesystem or
async runtime directly. That makes concurrency rebasing and undo hard
to test without temp directories or live sockets.

## Decision

`tx` is a Cargo workspace with hexagonal crate layers that depend
inward only:

- `tx-domain`: pure, synchronous, zero-I/O domain (`Buffer`,
  `LineDelta`, `BlockKind`, verified span rebasing, checksum matching,
  protocol types). Never imports `std::fs`, `std::net`, or `tokio`.
- `tx-app`: synchronous workspace use cases (`Workspace`, atomic
  `batch`, `undo`, `commit`, `export`) depending only on `tx-domain`
  and a `FileStore` port trait (`OsFileStore` for production, in-memory
  fake for unit tests).
- `tx-daemon`: async Unix socket server, broadcast event bus, and
  client transport. Only crate that owns `tokio` networking.
- `tx-tui`: `ratatui` live watch TUI depending on `tx-domain` and
  `tx-daemon`.
- `tx-cli`: thin `tx` binary composition root wiring CLI args to
  `tx-daemon` and `tx-tui`.

`scripts/check_layers.py` enforces this dependency graph in CI via
`just layers`.

Rejected alternatives:

- Single crate with modules: Rust visibility does not prevent internal
  modules from pulling in `tokio` or `std::fs`, so boundaries erode.

## Consequences

- `tx-domain` and `tx-app` run unit and concurrency tests fast in
  memory with no sockets or temp files required.
- Adding an optional MCP adapter later adds one crate depending on
  `tx-daemon` without touching domain or use cases.
- Changing a shared type requires keeping `tx-domain` clean and free of
  transport concerns.
