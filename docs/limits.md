# Limits and guarantees

`tx` gives you a place to prepare and inspect a change before source files
change on disk.
That separation helps a person review agent work without exposing each
unfinished edit to builds.
It does not prove that the resulting code is correct.
An agent still needs to check the requested behavior and report what it
verified.

## What tx guarantees

Successful staged edits leave the source files unchanged on disk.
A failed program does not apply a subset of its edits.
For example, a rejected statement in a three-file program leaves none of
its edits staged.
Existing staged work remains in place.

Versioned edits reject later changes that overlap their targets.
Before a commit writes selected dirty buffers, it checks their disk files
for external changes.
Each source file write uses a temporary file in the same directory and an
atomic rename.
Readers therefore do not see a partly written target file from that write.

These guarantees cover operations through `tx`.
They do not stop another editor, script, or agent from writing directly to
the same files.
The [recovery guide](recovery.md) explains how to preserve work after an
external change.

## What a transaction does not guarantee

A transaction groups staged edits in `.tx/state.db`.
It is not a database transaction across disk files.
A commit is atomic per file, not across the whole selection.

Suppose a commit replaces one file and then cannot replace the next file.
The first write remains on disk.
`tx` records the completed write and keeps the remaining changes staged.
The error lists the files that reached disk.
Inspect `tx status` and the disk result before retrying the remaining
paths.
`tx undo` refuses a transaction when a commit already wrote one of its files.

The disk checks do not lock out external editors.
Avoid concurrent external writes while a commit runs.
An agent should not report an entire change as committed after a partial
I/O failure.

## Persistence has a crash window

Each request saves its state to `.tx/state.db` before it replies.
A failed save fails the request with exit code `5` and keeps none of its
changes.
`tx commit` writes the source files first and then the database.
A crash between the two leaves the new text on disk and the buffers staged.
The next request that loads such a buffer fails with `STALE` and exit code
`4`.
It does not write the staged text again.
Run `tx reload` on the file to drop the buffer.
Save the staged diff when you need a separate artifact:

```sh
tx diff > ../staged-work.patch
```

This command leaves source files unchanged and saves the staged diff in
another file.
The state database does not replace Git history or backups.

## Idle state expires

After a commit, `tx` keeps the state of the file.
This keeps version numbers such as `@v5` valid.
`tx` drops that state when no request saves the file for 30 days.
It also drops each read record that no request saves for 30 days.
The file then loads again as `@v1`.
Each read record also holds a hash of the text that the read showed.
If the file changed on disk after that read, the file loads with a
newer version than the read.
An edit that names the old version then fails with `STALE`.
You must read the file again.
A file with staged edits never expires.

Read a file again before you edit it with a version from long ago.
The expiry keeps the state database small in a long-lived workspace.

## Text files and size limits

`tx` operates on UTF-8 text lines without a programming-language syntax
tree.
It can edit code, configuration, and prose through the same commands.
A file that mixes CRLF and LF line endings is refused, because a write
would change the ending of every line.
Convert the file to one style, then run `tx reload` on it.
A UTF-8 byte order mark at the start of a file is not part of line 1.
`tx` keeps it at byte 0 through every edit and writes it back on commit.
A search pattern such as `^#` matches line 1 as it does in other files.
A diff shows the mark on line 1 so that `git apply` accepts the patch.
A text substitution does not resolve symbols or references.
For example, replacing a function name can also change the same text in a
comment.

Brace, bracket, and paren blocks skip text after `//`.
They also skip text after `#` when the `#` starts a line.
They skip it too when a space follows the `#`.
A `#` in a color such as `#fff` is not a comment.
They skip text from `/*` to the next `*/`, across lines.
A `/*` inside a quoted string or after `//` does not start a comment.

For disk files, search skips content larger than 8 MiB and invalid UTF-8.
It also skips content with NUL bytes.
The disk reader checks the first 8 KiB for NUL bytes before completing the
read.
Search also checks the remaining content for NUL bytes.
Dirty staged buffers supply search content directly, without those
disk-read limits.
A missing search result therefore does not prove that the text is absent.

`find` and `ls` skip a file whose name is not valid UTF-8.
They also skip a `.tx-PID-N.tx-tmp` file, which a killed commit leaves.

`tx peek`, `tx exec`, and `tx reload` load files up to 32 MiB.
They refuse a larger file with exit code 3, and they stage nothing.
Each loaded line becomes one string in memory and in the state database.

## New files use a create statement

A new path has no file to load.
Stage the file with a `create` statement in `tx exec`.
The statement names the path and gives the lines of the new file.
No `touch` or other setup step is needed.
The file reaches disk only at `tx commit`.

Use `create` only when no file has the path yet.
To change an existing file, use `replace`, `insert`, or another verb.
See [Edit programs](exec.md) for the notation.

## Delete or rename a whole file

`tx exec` has no statement that deletes or renames a whole file.
Commit your staged edits of the file first.
Then use `git rm`, `git mv`, `rm`, or `mv`.

`tx` drops the buffer of a file that is gone and that has no staged edits.
A file that is gone but has staged edits stops `tx commit` with exit
code 4 and the message `STALE`.
Run `tx reload <path>` to drop those staged edits.
Then stage them again at the new path.

## A commit replaces the file

`tx commit` writes a new file and renames it over the target.
It keeps the mode and tries to keep the owner and group.
It does not keep extended attributes.
A hard link to the file does not see the new text.
Edit such a file by hand when you need those to stay.

## Builds and tests use disk

Compilers and ordinary test runners do not read staged buffers.
A passing test before commit does not validate the proposed staged change.
`tx run -- <cmd>` runs a build or test on the disk plus your staged edits,
with no commit.
The [run guide](run.md) lists its limits.
To run those checks without `tx run`, commit the required files first.
For a change confined to an existing `src/main.rs`, use:

```sh
tx diff src/main.rs
tx commit src/main.rs
```

The diff lets you inspect the complete staged result for that file.
`tx commit` refuses a file that holds another actor's staged edits.
Pass `--all` to write every actor's staged changes in that file.
Run the project's build and tests after the required files reach disk.
A `tx commit` does not create a Git commit.

## Platform and scope

`tx` uses Unix file APIs, such as file modes and inode numbers.
Use Linux or macOS; `tx` does not support native Windows.
`tx` coordinates one local workspace and does not synchronize edits
between machines.
Use `tx diff` patches or Git to transfer reviewed work.

People and agents use the same CLI.
`tx` does not require an MCP server.
