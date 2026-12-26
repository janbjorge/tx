# Recover from errors and coordinate work

Use this reference when `tx` rejects a command, disk changes externally, or
multiple agents share one workspace.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded. |
| `1` | `tx find` found no match, or `tx ls` found no file. |
| `2` | A command-line error: an unknown flag, a bad argument or regex, a path inside `.tx/`, no workspace, or a `.tx/` from a clone or a copy. `tx` ran no request. |
| `3` | The program failed: correct it and run it again. |
| `4` | A `CONFLICT` or `STALE`: read the file again and retry. |
| `5` | An I/O failure, such as a failed save or a failed write: report it. |

Exit `0` and `1` print to stdout.
Every other code prints its error to stderr.
Read the error text before retrying.

## Edit conflicts (exit 3 and 4)

Edits by other agents above or below your quoted lines do not matter.
If another agent changed a quoted line, the program fails with exit `3`.
If another agent edited inside a `start` and `end` span after your last
read, it fails with exit `4`.

Follow these steps:

1. Read the lines again.
2. Run `tx log <path>` to see the transactions on that file and their
   `--intent`.
3. Send a new `tx exec` program.
4. Ask the person only when the intended result remains unclear.

## External disk changes (exit 4)

`STALE` with exit code `4` means the file on disk changed outside `tx`.
Follow these steps to recover without losing staged work:

1. Run `tx diff` to inspect and preserve needed staged edits.
2. Run `tx reload <path>` to load the current disk content.
3. Reapply the needed edits against the new content.

`tx reload` discards staged content for the selected files.
A multi-file staged transaction requires all its files in the reload command.

## Undo (`tx undo [tx_id...]`)

A bare `tx undo` undoes your latest staged transaction.
`tx undo <tx_id>...` undoes any staged transactions: all of them, or none.
It refuses when a newer transaction edits one of the same files, and names it.
Pass both IDs to undo both.

Undo a transaction of another actor only when you mean to drop that work.

Undo cannot reverse committed writes.
Reloads or newer committed changes on the same file can also block undo.

Run `tx peek` before you edit restored text.

## Multi-agent workspaces

Parallel agents must share one workspace root, the directory with `.tx/`.
Set the same absolute `TX_ROOT` for every participant when running outside
that directory.
Never use `git worktree` for parallel `tx` agents.

Set `TX_AGENT=<name>` or pass `--agent <name>` to identify each agent.
Without it, a Claude Code session uses `session-` plus the first 8 characters
of its session id.
Actor names label transactions; they do not lock or reserve files.

`tx commit` refuses a file that holds staged edits from another agent.
Wait for that agent to finish, or review the file and run
`tx commit --all <path>`.

Use these commands to inspect shared work:

- `tx agents`: list active actors and their staged files.
- `tx status`: list dirty files and the count of staged transactions.
- `tx diff`: print the staged changes as one unified patch.
- `tx watch --follow <name>`: follow one actor's transactions live.

## New files

Use a `create` call in `tx exec` to stage a new file.
It names the path and gives the lines of the file.
Use it only when no file has the path yet.
The file reaches disk at `tx commit`.
Do not `touch` the path first.

## Delete or rename a whole file

Use `delete_file(file)` or `rename_file(file, to)` in `tx exec`.
The disk changes at `tx commit`, and `tx undo` takes the call back before
that.
Send any other edit of the file in another program.
For a binary file or a directory, use `git rm`, `git mv`, `rm`, or
`mv`.
If something else removed a file with staged edits, `tx commit` fails
with exit `4` and `STALE`.
Run `tx reload <path>` to drop those edits, then stage them again at
the new path.

## Commit and handoff

Builds and tests read disk, not staged buffers.
Test your change with `tx run -- <cmd>` and keep it staged until the
checks pass.
Then run `tx commit [path...]`.
Commit earlier only when a tool needs the real disk.

After a partial I/O failure on commit, inspect `tx status` and disk before
retrying.

Include these facts at handoff:

- What changed.
- Which checks and tests you ran.
- Any remaining work or unverified behavior.
- Whether changes remain staged or reached disk.

A `tx commit` writes staged buffers to disk; it is not a Git commit.
