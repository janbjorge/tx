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

The root defaults to the current directory, not the nearest Git root.
Without an actor name, a Claude Code session uses `session-` and the
first 8 characters of its session id.
Otherwise the actor defaults to `agent`.
Paths in requests are relative to the workspace root.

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
`--intent` explains why the change is necessary.
`--diff` adds the full diff after the report lines.
`tx exec --help` prints the notation.
An `OK` response confirms acceptance, but does not check code correctness.
One `tx undo` reverts the whole program.

A numbered span needs the buffer version from a read, as in `path@v1`.
A span never snaps to a nearby line.

Exit code `2` means a selection or a check failed.
For example, a `where|` line located zero or several lines.
Exit code `3` means the program did not parse, a pattern is not valid, or
a file is missing.
Exit code `4` means a staged file changed on disk.
If several statements fail, the reply has one error for each of them.
The exit code is the code of the first error.
The [edit program guide](exec.md) gives the notation, examples, and errors.

## Apply a batch

Use `batch` from a script that builds its edits as JSON.
All operations succeed in memory, or none apply.
This example expects the original file from [the tutorial][tutorial].
Run it instead of the tutorial's program, not after it.

```sh
tx batch --intent "change the greeting" <<'EOF'
{
  "ops": [
    {
      "op": "replace",
      "path": "greeting.txt",
      "version": 1,
      "start": 1,
      "end": 1,
      "start_match": "Hello, world.",
      "text": "Hello from tx.\n"
    }
  ]
}
EOF
```

Operations can share a base version.
Later operations rebase across earlier operations in the batch.
A missed anchor adjusts to a unique match within two lines.
An insert adjusts indentation, and a substitution needs no expected count.
The optional top-level `expect_subs` checks the batch's total substitution
count.
Run `tx batch --help` for the full operation schema.

## Inspect

Use status for the current scope, the log for intent, and a diff for content.
Agent filters help you inspect shared work without changing the commit scope.

```text
tx status [--json | --qf]
tx log [--limit N] [--by <agent>] [--json]
tx agents [--json]
tx stats [--by <agent>] [--json] [--reset]
tx diff [path] [--tx <id>] [--by <agent>] [--qf]
```

`log` returns 20 transactions by default.
A commit drops all but the newest 1000 committed or reverted
transactions from the log.
`stats` estimates token use from byte counts; it does not measure a model
provider's bill.
The `--qf` option produces editor quickfix output.
`diff --qf` cannot combine with `--tx`.
`diff --tx` shows a committed transaction only while the daemon
keeps its history.
A commit drops the oldest history, so an old committed transaction
has no diff.

## Finish or recover

Commit makes staged text available to builds, tests, and other disk tools.
When later edits undo earlier ones, commit writes no file.
It still marks those transactions committed.
Export creates a patch without committing or clearing staged changes.
Undo and reload change the staging area, with different effects.

```text
tx undo [tx_id]
tx commit [path...] [--all] [--json]
tx export [--patch | --tar <file.tar.gz>] [--by <agent>]
tx reload [path...]
tx shutdown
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

An export without `--tar` prints a unified diff.
The `--tar` path must stay inside the workspace.
Export refuses a path that names an existing or staged file.
Export and `diff --by` leave out files that a later commit already wrote.
An actor-filtered export can still depend on changes from other actors.
Check the receiving base before applying it.

Reload discards staged content for the selected files.
Without paths, it selects all loaded buffers.
A multi-file staged transaction requires all its files in the reload request.
Preserve needed work before reloading, as described in [recovery](recovery.md).
Shutdown saves state and stops the daemon; it does not discard staged work.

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
The parser returns syntax errors before sending a request to the daemon.

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded. |
| `2` | An edit conflicted, or a verification check failed. |
| `3` | A request, input, or I/O operation failed. |
| `4` | A staged file changed externally on disk. |

[tutorial]: getting-started.md#create-a-small-workspace
