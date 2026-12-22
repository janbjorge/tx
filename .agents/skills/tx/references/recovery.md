# Recover from errors and coordinate work

Use this reference when `tx` rejects a command, disk changes externally, or
multiple agents share one workspace.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded. |
| `1` | `tx find` found no match. |
| `2` | A command-line error: an unknown flag, a bad argument or regex, a path inside `.tx/`, no workspace, or a `.tx/` from a clone or an older `tx`. `tx` ran no request. |
| `3` | The program failed: correct it and run it again. |
| `4` | A `CONFLICT` or `STALE`: read the file again and retry. |
| `5` | An I/O failure, such as a failed save or a failed write: report it. |

Exit `0` and `1` print to stdout.
Every other code prints its error to stderr.
Read the error text before retrying.

## Edit conflicts and rebasing (exit 4)

Unrelated edits can move a numbered span without invalidating it.
`tx` rebases numbered spans across later changes.

Overlapping versioned edits fail with exit `4`.
Anchored edits also fail with exit `4` when another agent changed the matched
lines after your read.

Follow these steps after a conflict:

1. Read the returned current lines and buffer version.
2. Run `tx log <path>` to see the transactions on that file and their
   `--intent`.
3. Send a new `tx exec` program against the current version.
4. Ask the person only when the intended result remains unclear.

## External disk changes (exit 4)

Exit code `4` means the file on disk changed outside `tx`.
Follow these steps to recover without losing staged work:

1. Run `tx diff` to inspect and preserve needed staged edits.
2. Run `tx reload <path>` to load the current disk content.
3. Reapply the needed edits against the new buffer version.

`tx reload` discards staged content for the selected files.
A multi-file staged transaction requires all its files in the reload command.

## Undo (`tx undo [tx_id]`)

`tx undo [tx_id]` reverses only the latest staged transaction.
Transactions undo in LIFO order across all files in the workspace.
Undo newer staged transactions first, even when they touch separate files.

A bare `tx undo` refuses when another actor staged the latest transaction.
Pass `tx_id` only when you mean to undo that actor's work.

Undo cannot reverse committed writes.
Reloads or newer committed changes on the same file can also block undo.

Undo advances the buffer version without printing the new version.
Run `tx peek` before a numbered edit on restored text.
Use the new line numbers and version from that read.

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

Use a `create` statement in `tx exec` to stage a new file.
It names the path and gives the lines of the file.
Use it only when no file has the path yet.
The file reaches disk at `tx commit`.
Do not `touch` the path first.

## Delete or rename a whole file

`tx exec` cannot delete or rename a whole file.
Run `tx commit` for the file first, then use `git rm`, `git mv`,
`rm`, or `mv`.
A file that is gone but has staged edits fails `tx commit` with exit
`4` and `STALE`.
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
