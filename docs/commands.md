# Command reference

Use this page when you know the task and need the command syntax.
For a complete review and test cycle, read the [workflow guide](workflow.md).
Run `tx <command> --help` for the exact flags in your installed version.

## Global options

A workspace root determines which staged files and transactions you share.
An actor name identifies your changes in the log.
Set these once in the shell or pass them with each command.

| Option | Environment | Purpose |
| --- | --- | --- |
| `--root <path>` | `TX_ROOT` | Set the workspace root. |
| `--agent <name>` | `TX_AGENT` | Set the transaction actor. |
| | `TX_EXEC_STDIN_TIMEOUT` | Set the seconds `exec` waits for a program on stdin (default 5, `0` waits forever). |

Without `--root`, `tx` searches upward from the current directory for a
`.tx/` directory.
Outside a workspace, commands other than `tx init` fail with exit code `2`.
Without an actor name, a Claude Code session uses `session-` and the
first 8 characters of its session id.
Otherwise the actor defaults to `agent`.
Paths in requests are relative to the workspace root.
Paths inside `.tx/` are refused.

## Initialize a workspace

Create `.tx/` in the current directory (or `--root`) before staging edits:

```text
tx init
```

`tx init` creates `.tx/state.db` and a `.tx/.gitignore` file that ignores
the whole folder.
If an older `tx` left state for that root in `~/.cache/tx`, `tx init`
migrates it into `.tx/state.db`.

## Find and read

Use `find` to locate text and `peek` to read the exact target.
Keep the returned buffer version with the line numbers for a later edit.

```text
tx find <regex> [path...] [--max N]
tx peek <path> [N | start..end]
tx peek <path> --block <kind>:<line>
```

`find` returns at most 50 matches by default.
It trims and clips match text, so do not copy that output as file content.
Ranges use one-based line numbers and include both endpoints.
Block kinds are `indent`, `brace`, `bracket`, `paren`, and `para`.
The [buffer model](concepts.md) explains how versions and blocks work.

## Edit with a program

Use `exec` for every edit that you write by hand or by agent.
It changes staged buffers, not the source files on disk.
A program stages one change or several changes as one transaction, or it
stages nothing.
A line of text can locate each target, so a read is often unnecessary.

```text
tx exec [--intent TEXT] [--diff] < program
```

`exec` reads the program from stdin.
Quote the heredoc delimiter, as in `tx exec <<'TX'`.
If stdin stays open with no program for 5 seconds, `exec` fails with exit 3.
Set `TX_EXEC_STDIN_TIMEOUT` to change the seconds; `0` waits forever.
`--intent` explains why the change is necessary.
`--diff` adds the full diff after the report lines.
`tx exec --help` prints the notation.
An `OK` response confirms acceptance, but does not check code correctness.
One `tx undo` reverts the whole program.

A numbered span takes the buffer version from a read, as in `path@v1`.
`tx` accepts the span without it only when no edit since the file loaded
moved or changed those lines.

Exit code `2` means a selection or a check failed.
For example, a `where` field located zero or several lines.
Exit code `3` means the program did not parse, a pattern is not valid, or
a file is missing.
Exit code `4` means a staged file changed on disk.
If several statements fail, the reply has one error for each of them.
The exit code is the code of the first error.
The [edit program guide](exec.md) gives the notation, examples, and errors.

## Inspect

Use status for the current scope, the log for intent, and a diff for content.
Agent filters help you inspect shared work without changing the commit scope.

```text
tx status [--json | --qf]
tx log [--limit N] [--by <agent>] [--json]
tx agents [--json]
tx diff [path] [--tx <id>] [--by <agent>] [--qf]
```

`log` returns 20 transactions by default.
A commit drops all but the newest 1000 committed or reverted
transactions from the log.
The `--qf` option produces editor quickfix output.
`diff --qf` cannot combine with `--tx`.
`diff --tx` shows a committed transaction only while `.tx/state.db` keeps
its history.
A commit drops the oldest history, so an old committed transaction
has no diff.
`diff --by` leaves out files that a later commit already wrote.
An actor-filtered diff can still depend on changes from other actors.
Check the receiving base before applying it as a patch.

## Run a command on staged edits

Use `run` to build or test staged edits before you commit them.
The command sees the files on disk with the staged edits of one agent.
It writes to a private copy, so the files on disk do not change.
Each Git-tracked file that the command changes becomes a staged edit.

```text
tx run [--agent A] -- PROGRAM [ARGS...]
```

Write `--` before the program, so `tx` does not read its flags.
Run `tx commit` to write the staged edits to disk.
`tx` writes its own messages to stderr only.
The command keeps stdout.
`tx run` works on macOS only for now.
On Linux, it exits with code `125`.

Use `gc` to remove the views that `tx run` made.
A removed view costs time only: the next `tx run` builds it again.

```text
tx gc [--agent A]
```

`tx gc` removes each view that no run uses.
It keeps a view that a run uses now, and names it on stderr.
With `--agent A`, it looks at the view of A only.
It also removes the temporary entries that a crash left.
It never follows a symlink: it removes the link, not the target.
The line on stderr looks like this:
`tx gc: removed 2 views; skipped 1 in use (B)`.
`tx gc` works on all platforms.
It exits with `0`, or with `3` after an I/O error.

## Finish or recover

Commit makes staged text available to builds, tests, and other disk tools.
When later edits undo earlier ones, commit writes no file.
It still marks those transactions committed.
Undo and reload change the staging area, with different effects.

```text
tx undo [tx_id]
tx commit [path...] [--all] [--json]
tx reload [path...]
```

Undo reverses only the latest staged transaction, even when you supply an ID.
A bare `tx undo` refuses when another actor staged the latest transaction.
The error names that transaction and its actor.
Pass its ID to undo it.
Undo refuses a transaction when a commit already wrote one of its files.
A commit writes whole files.
It therefore refuses a file that holds staged edits of another actor.
The error names those transactions and their actors, and writes nothing.
With `--all`, commit writes such a file with the edits of every actor.
Without paths, commit selects the dirty files where you staged edits.
With `--all` and no paths, it selects all dirty buffers.
A commit is atomic per file, not across multiple files.
A commit writes every temporary file first.
A temporary file error therefore writes nothing.
A rename error can leave earlier files written, and the error lists them.

Reload discards staged content for the selected files.
Without paths, it selects all loaded buffers.
A multi-file staged transaction requires all its files in the reload request.
Preserve needed work before reloading, as described in [recovery](recovery.md).

## Watch, open, and integrate

Use watch for a live review or open a temporary preview in your editor.
Changes to the preview do not become staged transactions.

```text
tx watch [--follow <agent>] [--session <name>]
tx open <path> [--editor <command>] [--line N] [--no-diff]
tx hook [--enforce]
```

The [watch and editor guide](watch.md) covers keys, previews, and quickfix.
The [agent guide](agents.md) explains optional hooks and shared workspaces.

## Exit codes

Read the error text with the exit code to choose the next action.
An edit conflict and a command-line syntax error can both return `2`.
The parser returns syntax errors before opening the workspace.

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded. |
| `2` | An edit conflicted, or a verification check failed. |
| `3` | A request, input, or I/O operation failed. |
| `4` | A staged file changed externally on disk. |
| `125` | `tx run` failed before the program started, or write-back failed. |
| `126` | `tx run` found the program, but the program cannot run. |
| `127` | `tx run` did not find the program. |

`tx run` passes the exit code of the command through.
A signal that stops the command also stops `tx` with the same signal.
The codes `125`, `126`, and `127` above apply to `tx run` only.
`tx gc` uses `0` and `3` only.
