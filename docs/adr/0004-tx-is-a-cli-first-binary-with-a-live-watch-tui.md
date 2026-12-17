# ADR-0004: tx is a CLI-first binary with a live watch TUI

Status: Accepted 2026-12-09; revised 2026-12-17

## Context

Agents need compact output, and humans need visibility into staged edits.
MCP servers require client integration. Some clients include tool schemas
in prompts even when unused. A CLI works with standard Unix tools
without MCP-specific configuration.

Background CLI edits can be difficult to supervise from a terminal.
In one [benchmark][research], input tokens were about 88% of all tokens.
Tool output becomes input when the agent reads it.

## Decision

`tx` ships as a single CLI binary. Agents invoke `find`, `peek`, `exec`,
`undo`, and `commit` through stdin/stdout. Exit codes
include `0` for success and `2` for edit conflicts or verification
failures. Code `3` covers request, input, and I/O errors; code `4`
reports stale disk content.
The argument parser can also return `2` for invalid command syntax.
`tx run` uses the exit codes of Unix wrapper commands instead
(ADR-0013).
Non-TTY output stays compact, deterministic, and free of ANSI codes.

Output is short by default:

- A successful edit prints one `OK tx#N` line for each operation.
  The line gives the new version, line range, and `+added -removed`
  counts. A boundary view shows one context line on each side and the
  first and last new line. A `sub` statement prints only the `OK` line.
- `--diff` adds the full diff after the `OK` lines.
  `tx diff` prints the full staged diff.
- `tx find` prints one `path@vN` header for each file, then `LINE:TEXT`
  matches. It trims indentation and clips text at 200 characters.
- `tx peek` and conflict views use the bare gutter `LINE|TEXT`.
- A conflict on a span longer than 12 lines shows only the first and
  last parts of the span.

New file content passes through stdin heredocs.
Quoted heredoc delimiters prevent shell expansion of their content.
Programs for `tx exec` use the notation of ADR-0011.
The owner removed the single-edit commands on 2026-12-10, and then
`tx batch` with its JSON ops. `exec` is the only edit command.

Humans run `tx watch` in an adjacent terminal pane. It polls the events
that each request saves (ADR-0009). It shows a transaction log, focus
banner, colored diff view, and follow toggle. The `U` key requests undo;
the `c` key requests commit.

Rejected alternatives:

- An MCP-first server requires MCP-capable clients and can add prompt
  schema overhead. An optional wrapper could send the same `Request`
  values if sandboxed clients need it.
- A disk-only sidecar viewer (`sideye`/`teep` style) sees files only after
  writes. It cannot show staged intent, agent focus, or pre-commit undo.
- A full diff after each edit repeats the agent's new text as input
  tokens. The boundary view confirms the edit boundaries with less text.
- A padded gutter and `path@vN:LINE:` on each `find` match add input
  tokens. The repeated path adds no information after the file header.

## Consequences

- Agents, scripts, and CI jobs can use `tx` where shell access and the
  supported runtime are available.
- `tx` does not require prompt tool schemas when unused.
- The edit response confirms the change without another `tx diff` or
  `tx peek` call.
- Humans can observe focus and undo the latest staged transaction before
  commit, subject to undo checks.
- Agents without shell access need an integration such as an MCP adapter.

[research]: https://github.com/janbjorge/tx/blob/main/research/EDIT_INTERFACES.md
