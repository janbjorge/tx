# ADR-0004: tx is a CLI-first binary with a live watch TUI

Status: Accepted 2026-12-09; revised 2026-12-09

## Context

MCP servers inject tool schemas into every prompt even when unused,
require per-client configuration, and break composability with standard
Unix tools. At the same time, raw CLI edits from background agents are
opaque to humans supervising them in a terminal. Input tokens dominate
agent cost: about 88% of total tokens in one benchmark
(`research/EDIT_INTERFACES.md`). An agent reads every byte that `tx`
prints.

## Decision

`tx` ships as a single CLI binary. Agents invoke subcommands (`find`,
`peek`, `replace`, `insert`, `delete`, `move`, `sub`, `batch`, `undo`,
`commit`, `export`) directly over stdin/stdout with predictable exit
codes (`0` applied, `2` conflict, `3` usage error, `4` stale disk).
Non-TTY output stays compact, deterministic, and free of ANSI codes.

Output is terse by default:

- A successful edit prints one `OK tx#N` line for each op. The line
  gives the new version, the new line range, and the `+added -removed`
  counts. A short boundary view follows: one context line on each side
  and the first and last new line. `tx sub` prints the `OK` line only.
- `--diff` on an edit command prints the full diff instead. `tx diff`
  prints the full staged diff.
- `tx find` prints one `path@vN` header for each file, then `LINE:TEXT`
  hits. It trims indentation and clips text at 200 characters.
- `tx peek` and conflict viewports use the bare gutter `LINE|TEXT`.
- A conflict on a span of more than 12 lines shows only its head and
  tail.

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
- Full diff after each edit: the agent reads its own new text again as
  input tokens. The boundary view confirms the seam at a fixed size.
- Padded gutter and `path@vN:LINE:` on each `find` hit: the padding and
  the repeated path add input tokens and no information.

## Consequences

- Works immediately with any coding agent, shell script, or CI job.
- Zero prompt token overhead when `tx` is not in use.
- An agent does not need `tx diff` or a second `tx peek` to confirm an
  edit.
- Humans can observe agent focus and revert bad edits before files
  touch disk.
- Agents that lack shell access cannot call `tx` directly until an
  optional MCP adapter is added.
