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
`tx` refuses paths inside `.tx/`.

## Initialize a workspace

Create `.tx/` in the current directory (or `--root`) before you stage edits:

```text
tx init
```

`tx init` creates `.tx/state.db` and a `.tx/.gitignore` file that ignores
the whole folder.
It gives `.tx/` mode `0700`, so other users cannot read the staged text.
Run `chmod 700 .tx` once in a workspace that an older `tx` made.

## Find and read

Use `find` to locate text and `peek` to read the exact target.
Keep the returned buffer version with the line numbers for a later edit.

```text
tx find <regex> [path...] [--max N]
tx peek <path> [N | start..end]
tx peek <path> --block <kind>:<line>
tx outline <path> [line]
tx ls [path...] [--match REGEX] [--max N]
```

`find` returns at most 50 matches by default.
`--max` takes a whole number of 1 or more; `--max 0` is a usage error.
`find` keeps the indentation of a match, trims trailing space, and clips long
text, so do not copy that output as file content.
Ranges use one-based line numbers and include both endpoints.
Block kinds are `indent`, `brace`, `bracket`, `paren`, and `para`.
`outline` prints a file as closed indent folds, as vim does with
`foldmethod=indent`.
It shows each top-level line with its number, and each run of deeper lines
as one `... (N lines)` line.
`outline` leaves out blank lines and lines of closing delimiters only,
such as `}`.
`tx outline <path> <line>` opens the fold at that line: it shows the
indent block that starts there, one level deeper.
Use it to find a target in a large file without reading all of it.
`ls` prints one `path@vN` line for each file, in the order that `find`
reads them.
It skips the `.git/` and `.tx/` folders and every file that a `.gitignore`,
`.ignore`, `.rgignore`, or `.fdignore` file excludes, also without a Git
repository.
`find` follows the same rules.
A file with staged edits has the suffix `dirty`, and a staged new file has
`new`.
`--match` keeps the paths that match a regular expression.
`ls` lists 200 files by default and prints how many it left out.
It exits `1` when it lists no file.
Chain the read commands with a path of `-`.
It reads the `path@vN` and `LINE:TEXT` lines that `find` and `ls` print.
`tx find <regex> | tx peek -` shows each hit with 3 lines of context.
`tx ls --match <regex> | tx find <regex> -` searches only those files.
`tx ls | tx outline -` outlines every listed file.
With no address on stdin, the command prints `0 addresses` and exits `1`.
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
If stdin stays open with no program for 5 seconds, `exec` fails with exit 2.
Set `TX_EXEC_STDIN_TIMEOUT` to change the seconds; `0` waits forever.
A command with a path of `-` has no timeout: it waits for the end of stdin.
`--intent` explains why the change is necessary.
`--diff` adds the full diff after the report lines.
`tx exec --help` prints the notation.
An `OK` response confirms acceptance, but does not check code correctness.
One `tx undo` reverts the whole program.

A numbered span takes the buffer version from a read, as in `path@v1`.
`tx` accepts the span without it only when no edit since the file loaded
moved or changed those lines.

Exit code `3` means the program failed: it did not parse, a selection or a
check failed, or a file is missing.
For example, a `where` field located zero or several lines.
Exit code `4` means a `CONFLICT` or `STALE`: another edit or a disk change
came after your read.
If several statements fail, the reply has one error for each of them.
The exit code is the code of the first error.
The [edit program guide](exec.md) gives the notation, examples, and errors.

## Inspect

Use status for the current scope, the log for intent, and a diff for content.
Agent filters help you inspect shared work without changing the commit scope.

```text
tx status [--json]
tx log [path] [--limit N] [--by <agent>] [--json]
tx agents [--json]
tx diff [path] [--tx <id>] [--by <agent>]
```

`log` returns 20 transactions by default.
Give `log` a path to list only the transactions that changed that file.
Use it to learn who changed a file and why before you edit it.
A path that no transaction touched gives `no transactions`.
Each log row shows the time `tx` staged the transaction, in UTC.
With `--json`, each transaction has `staged_at_ms` and `done_at_ms`.
These are Unix times in milliseconds.
`done_at_ms` is the time of the commit or the undo.
A time of `0` is unknown: the transaction is not done yet, or an older
`tx` saved it.
The text output shows an unknown time as `-`.
`agents` shows the newest time of each agent as `last:`.
With `--json`, each agent has `first_at_ms` and `last_at_ms`.
A commit drops all but the newest 1000 committed or reverted
transactions from the log.
`diff --tx` shows a committed transaction only while `.tx/state.db` keeps
its history.
A commit drops the oldest history, so an old committed transaction
has no diff.
`diff --by` leaves out files that a later commit already wrote.
An actor-filtered diff can still depend on changes from other actors.
Check the receiving base before applying it as a patch.

## Finish or recover

Commit makes staged text available to builds, tests, and other disk tools.
When later edits undo earlier ones, commit writes no file.
It still marks those transactions committed.
Undo and reload change the staging area in different ways.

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
A bare reload drops a clean buffer whose file no longer loads.
A dirty buffer or a named path keeps the load error.
A reload that drops a buffer records an event, also when it reverts no
staged transaction.
A multi-file staged transaction requires all its files in the reload request.
Preserve needed work before you reload.
The [recovery](recovery.md) guide explains how.

## Build on staged edits

Use `run` to build or test your staged edits before you commit them.
The command sees the files on disk and the files where you staged edits.

```text
tx run -- <cmd>...
```

The command writes into memory, and its writes are lost at exit.
`target/` and `.tx/` are not in the view.
The exit code is the code of the command, or 128 plus the signal number
when a signal ends it.
If `tx` cannot set up the view, it prints the error and exits with `5`.
For example, `tx run -- cargo test` runs the tests on your staged edits.
The [run guide](run.md) explains the view and its limits.

## Watch and integrate

Use watch for a live review.

```text
tx watch [--follow <agent>] [--session <name>]
tx hook [--enforce]
```

The [watch guide](watch.md) covers keys.
The [agent guide](agents.md) explains optional hooks and shared workspaces.

## Exit codes

Read the error text with the exit code to choose the next action.
Exit codes `0` and `1` print to stdout, like grep.
Every other code prints its error to stderr.

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded. |
| `1` | `tx find` found no match. |
| `2` | A command-line error: an unknown flag, a bad argument or regex, a path inside `.tx/`, or no workspace. `tx` ran no request. |
| `3` | The program failed: correct it and run it again. |
| `4` | A `CONFLICT` or `STALE`: read the file again and retry. |
| `5` | An I/O failure, such as a failed save or a failed write: report it. |
