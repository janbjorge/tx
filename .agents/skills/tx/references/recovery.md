# Recover from errors and coordinate work

Use this reference when `tx` rejects a command, disk changes externally, or
multiple agents share one workspace.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Command succeeded or transaction staged. |
| `2` | Selection, check, edit conflict, or CLI syntax error. |
| `3` | Invalid `tx exec` program or stdin timeout. |
| `4` | Disk file changed externally (stale buffer). |

Read the error text on exit `2` before retrying.

## Edit conflicts and rebasing (exit 2)

Unrelated edits can move a numbered span without invalidating it.
`tx` rebases numbered spans across later changes.

Overlapping versioned edits fail with exit `2`.
Anchored edits also fail with exit `2` when another agent changed the matched
lines after your read.

Follow these steps after a conflict:

1. Read the returned current lines and buffer version.
2. Run `tx log` to inspect the other transaction's `--intent`.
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
- `tx status --qf`: show workspace status in quickfix format.
- `tx diff --qf`: show staged diffs in quickfix format.
- `tx watch --follow <name>`: follow one actor's transactions live.

## New files

`tx` edits existing files only.
New files need an initial disk entry before `tx` can stage content.

1. Create an empty file at the new path. Never truncate an existing file.
2. Stage the content with an `insert` statement in `tx exec`.
3. Use `before first line` or `after last line` as the insert place.

Creating the empty file changes disk outside `tx`.

## Commit and handoff

Builds and tests read disk, not staged buffers.
Run `tx commit [path...]` before building or testing your change.

After a partial I/O failure on commit, inspect `tx status` and disk before
retrying.

Include these facts at handoff:

- What changed.
- Which checks and tests you ran.
- Any remaining work or unverified behavior.
- Whether changes remain staged or reached disk.

A `tx commit` writes staged buffers to disk; it is not a Git commit.
