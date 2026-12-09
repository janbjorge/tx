# Review and commit

Staging gives you a review point before a change reaches disk.
Use that point to inspect intent, remove mistakes, and choose the files
that you want to test.

## Review staged work

Run these commands from the workspace root:

```sh
tx status
tx log --limit 10
tx diff
```

`status` lists dirty buffers.
`log` lists transactions and their intent.
`diff` compares staged content with the disk baseline.

Narrow the review when needed:

```sh
tx diff src/main.rs
tx diff --by worker-a
tx diff --tx 12
```

The file path, agent name, and transaction ID are examples.
Use values from your workspace.

For continuous review, use [tx watch](watch.md).

## Undo a staged transaction

Undo the latest staged transaction:

```sh
tx undo
```

You can supply the latest staged transaction's ID from `tx log`:

```sh
tx undo 12
```

The ID must identify the latest staged transaction.
Undo newer staged transactions before older ones, even for separate files.
Undo cannot reverse committed writes.
A reload or a newer committed change to the same file can also block undo.

## Commit selected files

```sh
tx commit src/main.rs src/lib.rs
```

A path limits the commit to that file.
It does not limit the commit to one agent's edits.
All staged changes in each selected file reach disk.

Run `tx commit` without paths to write all dirty buffers.
Then run the build and tests for your project.
Those tools cannot read the daemon's staged buffers.

`tx` checks disk hashes before it writes the selected files.
If a file changed externally, the commit fails with `STALE`.
See [recovery](recovery.md) before you reload a dirty buffer.

Each file write uses an atomic rename.
A multi-file commit can still write some files before an I/O failure.
Inspect `tx status` and disk files after such a failure.

## Export without replacing source files

Print one unified diff:

```sh
tx export --patch
```

Save that diff outside the workspace:

```sh
tx export --patch > ../tx-changes.patch
```

Or create an archive of numbered Git patches:

```sh
tx export --tar tx-changes.tar.gz
```

The archive contains one patch per staged transaction.
Each patch records the actor and intent.
Extract the archive before you apply its patch files with `git am`.

Export does not commit or clear staged changes.
The archive path must stay inside the workspace.
Shell redirection can write a patch outside the workspace.
The staged source files remain unchanged.

## Stop the daemon

```sh
tx shutdown
```

A normal shutdown flushes saved state.
The next request starts a daemon and restores that state.
Shutdown does not discard staged changes.

See [limits and guarantees](limits.md) for crash recovery limits.
