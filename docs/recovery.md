# Recover from conflicts

A rejected edit often means that someone else changed the text first.
`tx` stops the edit so you can keep both the existing work and the intended
result in view.
Read the error message before you repeat a command.
An agent can handle a clear retry and explain any remaining conflict to
the person who owns the task.

## An edit overlaps another change

Suppose two agents read the same function and both try to replace it.
The first edit can succeed.
The second edit returns `CONFLICT` with exit code `2` if its target overlaps
the first change.
A text-anchored edit also returns `CONFLICT` if another agent changed
its target after your last read of the file.
The response identifies the conflicting transaction and shows current
lines with their buffer version.

Read those lines, then inspect the transaction log:

```sh
tx log
```

The log gives you the actor and intent behind the other change.
Check whether your intended result still needs an edit.
Submit a new program with the current version and anchors if it does.
Do not retry the same stale edit without checking its target.
The [buffer model](concepts.md) explains how `tx` detects overlaps.

For agent work, preserve the other change when it fits the requested
result.
Explain the competing changes to the human if their intended combination
remains unclear.
A newer version number alone does not resolve that question.

## A check does not match

A program checks text on each target line.
A `where` field must locate exactly one line.
The `first` and `last` fields must match the ends of a numbered span.
A missing or ambiguous match rejects the full program.
A numbered span never snaps to a nearby line.

The error names the program line and says what to write.
The reply has one error for each statement that fails.
A `where` error lists the lines that the text located.
An anchor mismatch shows the lines as they read now.
Use those lines to choose text that identifies the intended target.
Then submit the corrected program with the current version and coordinates.

## A substitution fails

A substitution can match fewer lines than you expect or change no text.
A `sub` statement rejects the full program when a check fails.
The `expect` line states the exact number of substitutions.
The error reports the count that `tx` found in each file.
It also lists the lines that have a match.
A pattern can match nothing while its characters occur as literal text.
The error then gives the escaped pattern.
A replacement that changes no line also fails.

Check the pattern, target files, and expected count before another attempt.
Keep `expect` when it expresses the required result.
Change the number only after you confirm which substitutions you intend.
Removing the check does not explain why the original program failed.

## A file changed on disk

`STALE` returns exit code `4` when a disk file differs from its stored
baseline during commit.
For example, an editor can save a file while an agent holds staged edits
for it.
`tx` refuses to overwrite the external change.
A deleted or unreadable disk file can also produce `STALE`.

Suppose the affected file is `src/main.rs`.
Inspect its staged diff and save any work you need before reloading:

```sh
tx diff src/main.rs
tx diff > ../staged-before-reload.patch
```

The second command saves the workspace's staged diff, not only `src/main.rs`.
It describes changes against the saved disk baseline.
Inspect the current disk file with your editor to compare the external
change.

Reload replaces staged content with disk content.
It also prevents undo of older transactions that depend on the discarded
history.
After preserving needed work, reload a file whose staged transactions
contain no other paths:

```sh
tx reload src/main.rs
```

A multi-file staged transaction needs all its files in the reload request.
`tx` rejects a partial reload of such a transaction.
Include every file from each affected staged transaction.
For a transaction that changed `src/main.rs` and `src/config.rs`, use:

```sh
tx reload src/main.rs src/config.rs
```

Reload removes a buffered file if that file no longer exists on disk.
Without paths, `tx reload` reloads all open buffers and discards their
staged content.
Read the remaining files again before reapplying the required change.
Use the new buffer versions and preserve the external work that still
belongs in the result.
A reload, or a read after an external change, makes every older version
stale.
An edit that names an older version fails with a conflict, so read again.

## A commit fails during a disk write

A commit is atomic per file, not across all selected files.
A rename error can leave earlier files written and later files staged.
`tx` records the completed writes, so a failed command does not mean that
nothing reached disk.
`tx undo` refuses that transaction, because disk already holds part of it.

Read the error, then run `tx status` to find the remaining dirty buffers.
Compare the disk files with your intended result before retrying.
Fix the I/O problem and commit the remaining paths.
For agent work, report which files reached disk and which still need a
commit.
The [limits guide](limits.md) explains this boundary.

## The daemon or watch client stops

The daemon keeps the live staged content separately from your terminal.
Closing `tx watch` does not discard that content.
A normal daemon shutdown flushes pending state to SQLite.
The next request starts the daemon if needed and restores saved state.
If the daemon cannot start, the error names its log file.
A daemon refuses saved state from a newer `tx`: upgrade `tx` to read it.
The daemon writes its stderr to `~/.cache/tx/<root-hash>.log`.
An abrupt crash can lose changes that SQLite does not yet contain.

A running watch client reconnects and requests a complete state snapshot.
Reopen a closed view with the same `--session` name to restore its saved
view state:

```sh
tx watch --session review
```

A persistence warning in `tx status` means that saving state failed.
An edit, undo, or commit reply shows the same warning.
A shutdown reply shows it too, also when an upgrade stops the daemon.
Then saved state is incomplete, so compare the disk files and redo edits.
If the final save fails, `tx shutdown` shows the warning and exits with
code `3`.
The daemon then exits with an error.
Save important staged work with `tx diff` before you stop the daemon.
Check available disk space and permissions for its cache directory.
The [architecture guide](architecture.md#persist-state-outside-the-workspace)
shows where the daemon stores that cache.

## Check the exit code

Read the error text together with the exit code.
CLI argument errors can also return `2` before a request reaches the daemon.
Check stderr before treating every `2` as an edit conflict.
The [command reference](commands.md#exit-codes) lists the exit codes.
