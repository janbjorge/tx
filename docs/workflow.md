# Review, test, and share changes

A useful review answers two questions: does the change match the task,
and is it ready to test?
`tx` keeps that decision separate from writing the files.
You can inspect staged work, correct it, and choose which files reach disk.

This guide assumes that you or an agent already staged a change.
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

## Commit the files you want to test

A build cannot read the daemon's staged text.
When the required files are ready, commit them to disk.

```sh
tx commit src/main.rs src/lib.rs
```

This command writes the two selected files to disk.
`tx commit` refuses a file that also holds another actor's staged edits.
Pass `--all` to write every actor's staged changes in those files.
Without paths, `tx commit` writes only the dirty files you staged.
Run `tx commit --all` without paths to write all dirty buffers.

A transaction that touches several files remains staged while any of those
files is dirty.
The log can therefore show a staged transaction after a successful partial
commit.

Now run your project's normal build and tests.
For a Rust project, that can be `cargo test`.
If a test fails, stage the correction and commit the affected files again.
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
Export creates a patch without replacing the staged source files.
Use a unified diff when you want one reviewable artifact.

```sh
tx export --patch
```

To save it outside the workspace, use shell redirection.

```sh
tx export --patch > ../tx-changes.patch
```

For transaction-by-transaction history, export an archive of numbered Git
patches.

```sh
tx export --tar tx-changes.tar.gz
```

The archive contains one patch per staged transaction.
Each patch records the actor and intent.
Extract the archive before applying its patch files with `git am`.
The receiving repository must have a compatible base for those patches.

Export does not commit or clear staged changes.
The archive path must stay inside the workspace.
Shell redirection can write a unified patch outside the workspace.
If you have not committed and tested the staged work, tell the recipient.

## Pause without discarding the work

A normal daemon shutdown saves staged state for the next session.
Use it when you want to stop the background process.

```sh
tx shutdown
```

The next request starts a daemon and restores the saved state.
Shutdown does not discard staged changes.
An abrupt crash can lose recent changes that were not yet saved.
Read [limits and guarantees](limits.md) for the persistence boundary.
