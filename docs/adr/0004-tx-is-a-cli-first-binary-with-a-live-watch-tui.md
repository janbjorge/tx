# ADR-0004: tx is a CLI-first binary with a live watch TUI

Status: Accepted 2026-12-09

## Context

MCP servers inject tool schemas into every prompt even when unused,
require per-client configuration, and break composability with standard
Unix tools. At the same time, raw CLI edits from background agents are
opaque to humans supervising them in a terminal.

## Decision

`tx` ships as a single CLI binary. Agents invoke subcommands (`find`,
`peek`, `replace`, `insert`, `delete`, `move`, `batch`, `undo`,
`commit`, `export`) directly over stdin/stdout with predictable exit
codes (`0` applied, `2` conflict, `3` usage error, `4` stale disk).
Non-TTY output stays compact, deterministic, and free of ANSI codes.

New file content passes through stdin heredocs or JSON `batch` payloads
so models never fight shell escaping. Flag names use plain English
words already common in model pretraining data rather than a novel DSL.

Humans run `tx watch` in an adjacent terminal pane. It subscribes to
the daemon event bus and displays a live transaction log, focus banner,
colored diff viewport, follow toggle, and one-key undo (`u`) or commit
(`c`).

Rejected alternatives:

- MCP-first server: adds permanent context schema tax and limits use to
  MCP-capable clients. A thin MCP wrapper can sit on top of the same
  socket protocol later if sandboxed clients require it.
- Separate read-only sidecar viewer (`sideye`/`teep` style): only sees
  files after disk write, so it cannot show staged intent, agent focus,
  or pre-disk undo.

## Consequences

- Works immediately with any coding agent, shell script, or CI job.
- Zero prompt token overhead when `tx` is not in use.
- Humans can observe agent focus and revert bad edits before files
  touch disk.
- Agents that lack shell access cannot call `tx` directly until an
  optional MCP adapter is added.
