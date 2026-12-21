# Review, test, and share changes

A useful review answers two questions: does the change match the task,
and is it ready to test?
`tx` keeps that decision separate from writing the files.
You can inspect staged work, correct it, and choose which files reach disk.

Start with a change that you or an agent already staged.
For a complete example from an empty directory, use
[install and try tx](getting-started.md).

## Understand what changed

Suppose an agent updates a configuration file and its documentation.
Start with the workspace status to see which files have staged changes.
Read the transaction log for the reasons behind those changes.
Then inspect the diff for the result.

```sh
tx status
tx log --limit 10
tx diff
```

`status` lists dirty buffers, which contain text that differs from disk.
`log` lists transactions and their intent.
`diff` compares staged text with the stored disk baseline.

For a larger task, narrow the review to a file, an agent, or a transaction.
Replace these example values with values from your workspace.

```sh
tx diff src/main.rs
tx diff --by worker-a
tx diff --tx 12
```

These filters change what you see, not what a later commit writes.
Use [tx watch](watch.md) if you want to follow work as it happens.

## Correct work before writing it

If the latest staged transaction is wrong, undo it.
The source files on disk remain unchanged.

```sh
tx undo
```

You can also name that transaction with its ID from `tx log`.

```sh
tx undo 12
```

The ID must identify the latest staged transaction.
A bare `tx undo` refuses when another actor staged that transaction.
Pass its ID to undo it.
Undo newer staged transactions before older ones, even for separate files.
To correct an earlier change without undoing later work, prepare a new edit.
You can ask the agent to make that correction through `tx`.

Undo cannot reverse committed writes.
A reload or a newer committed change to the same file can also block undo.
Use [recovery](recovery.md) when the staged state no longer matches your
expectations.

Undo restores text but advances the buffer version.
Run `tx peek` before the next edit to get current coordinates and a version.
Do not reuse the pre-undo version for the restored text.

## Test staged edits, then commit what passes

![Stage, test with tx run, then commit the files that pass](images/test-then-commit.svg)

Keep your edits staged while you test them.
A build cannot read the staged text in `.tx/`.
Run it through `tx run` instead.
The command sees disk plus your staged edits.
Other agents see none of them.
The [run guide](run.md) explains what that command sees.

```sh
tx run -- cargo test
```

If a test fails, stage the correction and run the test again.
When the checks pass, commit the files that you tested.

```sh
tx commit src/main.rs src/lib.rs
```

This command writes the two selected files to disk.
Commit earlier only when a tool needs the real disk, such as Git or an editor.
`tx commit` refuses a file that also holds another actor's staged edits.
Pass `--all` to write every actor's staged changes in those files.
Without paths, `tx commit` writes only the dirty files you staged.
Run `tx commit --all` without paths to write all dirty buffers.

A transaction that touches several files remains staged while any of those
files is dirty.
The log can therefore show a staged transaction after a successful partial
commit.

Create a Git commit after the work passes the checks you require.
A `tx commit` does not create that Git history entry.

Before writing, `tx` checks whether the selected disk files changed
externally.
A changed file causes a `STALE` error.
Follow [recovery](recovery.md) before you reload a dirty buffer.
Each write uses an atomic rename, but a multi-file commit can fail after
some files reach disk.
After an I/O failure, inspect `tx status` and the disk files before retrying.

## Send a patch instead

You may want another person to apply the work in a different workspace.
`tx diff` prints the staged changes as one unified patch.
It does not commit or clear staged changes.

```sh
tx diff > ../tx-changes.patch
```

The recipient applies the patch with `git apply`.
The receiving repository must have a compatible base for the patch.
If you have not committed and tested the staged work, tell the recipient.

## Pause without discarding the work

Staged work stays in `.tx/state.db` between commands.
No background process runs, so you have nothing to stop.
Close your terminal or `tx watch` at any time.
The next command reads the saved state.
An abrupt crash loses only the request that was running.
Read [limits and guarantees](limits.md) for the persistence boundary.
