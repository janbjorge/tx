# Review, test, and share changes

Review answers two questions: does the change match the task, and is it
ready to test? `tx` keeps that decision separate from writing files.
To start from an empty directory, see
[install and try tx](getting-started.md).

## Understand what changed

`tx status` lists files with staged edits. `tx log --limit 10` lists
transactions and their intent. `tx diff` shows what a commit writes.
Staged text differs from disk until you commit. See
[why your editor shows the old text](concepts.md#why-your-editor-still-shows-the-old-text).

Narrow a large review with a file, an actor, or a transaction ID.
Filters change what you see, not what a later commit writes.

```sh
tx diff src/main.rs docs/
tx diff --by worker-a
tx diff --tx 12
```

To follow work live, use [tx watch](watch.md).

## Correct work before writing it

If a staged transaction is wrong, undo it. Disk stays unchanged.

```sh
tx undo
tx undo 14 12
```

A bare undo takes your latest staged transaction. Pass IDs to undo others:
all of them, or none. Undo refuses if a newer transaction edits the same file,
unless you pass that ID too. The rules are in
[finish or recover](commands.md#finish-or-recover). Undo gives the file a
new version. Run `tx peek` before your next edit.

## Test staged edits, then commit what passes

![Stage, test with tx run, then commit the files that pass](images/test-then-commit.svg)

A build cannot read staged text in `.tx/`. `tx run` shows it disk plus your
staged edits. No other agent sees them. See the [run guide](run.md).
If a test fails, stage a fix and run the test again. Then commit the files
that pass.

```sh
tx run -- cargo test
tx commit src/main.rs src/lib.rs
```

Commit earlier only when a tool needs the real disk, such as Git.
`tx commit` does not create a Git commit. Make the Git commit after your
checks pass.
Commit rules for shared files are in
[finish or recover](commands.md#finish-or-recover). After a `STALE` or I/O
error, see [recovery](recovery.md) and [limits](limits.md).

## Send a patch instead

`tx diff` prints staged changes as one unified patch. It does not commit
or clear them.

```sh
tx diff > ../tx-changes.patch
```

The recipient runs `git apply` in a repository with a compatible base.
Tell them if you have not committed and tested the work.

## Pause without discarding the work

Staged work stays in `.tx/state.db`. Close your terminal at any time. The
next command reads the saved state.
