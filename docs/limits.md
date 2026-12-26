# Limits and guarantees

`tx` lets you review a change before it touches disk.
It does not prove the code is correct. An `OK` means `tx` accepted the edit.
A passing test before commit does not validate it.
The agent must still test.

## What tx guarantees

- Staging leaves source files unchanged on disk.
- A failed program stages nothing. Earlier staged work stays.
- A program that is cut between two calls is not a failed program: `tx`
  stages the calls that arrived.
- An edit fails if its quoted lines are not in exactly one place.
- A `start` and `end` span fails if another agent edited it after your last
  read. [This check has gaps](exec.md#versions-and-conflicts).
- A commit checks each dirty buffer's disk file for external changes.
- Each file write uses a temporary file and an atomic rename, so readers
  never see a partly written file.

These hold for operations through `tx` only.
Another editor or agent can still write the same files.
See the [recovery guide](recovery.md).

## What a transaction does not guarantee

A commit is atomic per file, not across the whole selection.
A temporary file error writes nothing.
A rename error can leave earlier files on disk and the rest staged.
The error lists the files that reached disk.
Check `tx status` and the disk before you retry.
Never report the whole change as committed.

If later edits cancel earlier ones, `tx` writes no file, but the
transactions still count as committed.
`tx undo` refuses a transaction after a commit wrote one of its files.
See [finish or recover](commands.md#finish-or-recover).
Disk checks do not block external editors, so do not write the files
during a commit.

## Persistence has a crash window

Each request saves to `.tx/state.db` before it replies.
A failed save fails the request with exit code `5` and keeps no changes.
A long `tx commit` holds the write lock and delays other writers.

`tx commit` writes the source files first, then the database.
A crash between the two leaves new text on disk and the buffers staged.
The next request that loads such a buffer fails with `STALE` (exit code
`4`) and does not write the text again.
Run `tx reload` on the file to drop the buffer.
A kill during a commit can also leave a `.tx-PID-N.tx-tmp` file next to
the target. Delete it by hand.

The state database does not replace Git history or backups.
To keep staged work, [save a diff](workflow.md#send-a-patch-instead).
`tx` refuses a database with another schema version.
[Replace the state](recovery.md#replace-the-state-of-another-tx-version).

## Idle state expires

After 30 days without a save, `tx` drops a file's state and read records.
The file then loads as `@v1`.
Read the file again before you edit it.
A file with staged edits never expires.

Old history goes too, so the database stays small.
`tx` keeps the newest 1000 events.
A commit keeps the newest 1000 finished transactions, and at most 50 MiB
of their programs and diffs.
A commit also shrinks a database file over 100 MiB that is more than half
empty.
Staged transactions always stay.

## Text files and size limits

`tx` edits UTF-8 text lines and has no syntax tree.
A `replace` with `find` also changes the same text in a comment.

- `tx` refuses a file that mixes CRLF and LF. Convert it to one style,
  then run `tx reload`.
- A UTF-8 byte order mark stays at byte 0, outside line 1.
- A block of `tx peek` counts delimiters and skips text in double quotes. A
  delimiter in a comment counts too. If the block is wrong, read a line range.
- On disk, search skips content over 8 MiB, invalid UTF-8, and NUL bytes.
  A missing result does not prove the text is absent.
- `find` and `ls` skip invalid UTF-8 names and `.tx-PID-N.tx-tmp` files.
  `tx ls` lists 200 files by default.
- `tx peek`, `tx exec`, and `tx reload` refuse files over 32 MiB with exit
  code 3 and stage nothing.

## New files use a create call

Stage a new path with a `create` call in `tx exec`.
For an existing file, use `replace`, `insert`, or another call.
See [Edit programs](exec.md).

On a disk that ignores case, two new files whose names differ only in case
are one file. `tx commit` writes the first and refuses the second, which
stays staged.

## Delete or rename a whole file

Use `delete_file` and `rename_file` in `tx exec`.
See [Edit programs](exec.md#delete_file-and-rename_file).
They take text files that `tx exec` can edit.
For a binary file, a file over 32 MiB, or a directory, use `git rm`,
`git mv`, `rm`, or `mv`.

- `tx commit` leaves the empty directory of a removed file.
- `tx commit <old path>` is refused after a rename. Name both paths, or none.
- To change only the case of a name, rename the file two times, with a
  commit between.
- In `tx diff`, a new path has no executable mode. `tx commit` keeps the
  mode.

If something else removes a file with staged edits, `tx commit` stops with
exit code 4 and `STALE`.
Run `tx reload <path>` to drop those edits.
Then stage them again at the new path.

## A commit replaces the file

`tx commit` renames a new file over the target.
It keeps the mode, tries to keep the owner, and drops extended attributes.
A hard link does not see the new text.

## Builds and tests use disk

Compilers and test runners do not read staged buffers.
Use `tx run -- <cmd>` to test with your staged edits and no commit. See
the [run guide](run.md).
Otherwise,
[commit first](workflow.md#test-staged-edits-then-commit-what-passes).
`tx commit` does not create a Git commit.

`tx run` has platform limits:

- On macOS, the command's writes stay in memory, up to 4 GiB.
- On macOS, a crash leaves the mount for 8 to 30 s, with I/O errors. The next
  run of that agent can wait about 9 s for it.
- On Linux, the command writes to disk only in the build cache, and in
  `registry`, `git`, and `.package-cache` of the cargo home.
- On Linux, `tx run` refuses a `CARGO_TARGET_DIR` directory that holds the
  repository or the start directory.

## Platform and scope

`tx` uses Unix file APIs.
Use Linux or macOS. `tx` does not support native Windows.
`tx` manages one local workspace and does not sync between machines.
