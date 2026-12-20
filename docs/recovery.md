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
The second edit returns `CONFLICT` with exit code `4` if its target overlaps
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
Add a path, as in `tx log src/main.rs`, to list only the transactions
that changed that file.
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

## The watch client stops or a command crashes

`tx` keeps staged content in the workspace, in `.tx/state.db`.
Your terminal does not hold it, so closing `tx watch` does not discard it.
Each request saves its change in one database transaction before it
replies.
A crash, such as a killed process, loses only the request that was running.
The next command reads the last saved state.
`tx` refuses a store from a newer `tx`. Upgrade `tx` to read it.

`tx commit` writes the source files first and then saves its state.
A crash between the two leaves the new text on disk.
The next request that loads such a buffer fails with `STALE`.
It does not write the staged text again.
Run `tx reload` on the file to drop the buffer.

A running watch client reads new events every 100 ms.
After a failed read or missed events, it loads a complete state snapshot.
A kill during `tx commit` can also leave a `.NAME.PID.N.tx-tmp` file next
to the target. `tx` does not list it. Delete it by hand.

Reopen a closed view with the same `--session` name to restore its saved
view state:

```sh
tx watch --session review
```

A failed save fails the request with exit code `5`.
The request then keeps none of its changes.
Check available disk space and permissions for the `.tx/` directory.
The [architecture guide](architecture.md#keep-state-in-the-workspace)
describes that directory.

## Upgrade the state of an older tx

A new `tx` can change the format of `.tx/state.db`.
Its first command upgrades the state of tx 0.10 in place.
Staged work stays staged.
After the upgrade, an older `tx` refuses the state.

`tx` refuses the state of tx 0.9 or older.
First commit or undo the staged work with the old binary.
Then delete the `.tx/` directory and run `tx init` again.

## Check the exit code

Read the error text together with the exit code.
Exit `2` is a command-line error, such as a bad argument or a command
outside a workspace: `tx` ran no request.
Exit `3` asks you to correct the program, and exit `4` to read again.
`tx` prints errors to stderr.
The [command reference](commands.md#exit-codes) lists the exit codes.
