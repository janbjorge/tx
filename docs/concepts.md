# How staged edits work

A file on disk and a staged file can contain different text.
That separation lets you prepare a change before you accept it into your
working files.
Versions and transactions help `tx` keep track of the work between those
two states.

You can use the basic workflow without this model.
Read on when you need to understand a conflict, a review, or an undo.

## Why your editor still shows the old text

When `tx` loads a file, it keeps the text in a buffer.
A buffer is the editable copy of that file that `tx` keeps in `.tx/`.
`tx` also records the disk content's hash so it can detect external changes.
Edits change the buffer without replacing the source file on disk.

A dirty buffer contains text that differs from its disk baseline.
`tx diff` shows the difference, and `tx status` lists dirty buffers.
Your usual editor reads the disk file, not the buffer.
Use `tx watch` to follow staged changes as they arrive.

## Why line numbers need a version

Suppose an agent reads lines `10..12`.
Before it submits an edit, another agent inserts two lines above that range.
The same text now sits at lines `12..14`.
A line number alone cannot tell `tx` which text the first agent meant.

The target `src/main.rs@v3` gives those coordinates a reference point.
It means that the agent took the line numbers from buffer version `3`.
It does not request the historical file content.
`tx` maps those coordinates to the current buffer.

For example, the first agent can submit `10..12` with `@v1` after the
insertion above.
`tx` maps that range to `12..14`.
`tx` calls this adjustment rebasing.

![Two inserted lines move the same target from 10..12 to 12..14.][rebasing]

A change below the target does not move it.
A change that overlaps the target causes a conflict instead.
If the second agent changed line `11`, `tx` cannot choose which edit you
want.
The agent must inspect the current text before preparing another edit.

A version adds nothing when no edit since the file loaded moved or
changed the target.
Every version then gives the same lines, so `tx` accepts `lines N..N`
without a version.
If an edit did move or change them, `tx` refuses and asks for the
version from your read.

A disk change also makes a version old.
If the file changed on disk after your read, `tx` gives it a newer
version.
An edit that names your version then fails, also when the target is
one line.
Read the file again, then retry.

Internally, each applied change records a `LineDelta`.
It stores the position, old length, new length, actor, and transaction ID.
Those records let `tx` follow the target through later changes.

## How anchors check the intended text

A version tells `tx` how to interpret coordinates.
An anchor adds a text check at the target.
For example, a `first` field with the text `timeout` checks that the first
line of a span contains `timeout`.
It does not require the entire line to equal that word.

In a program, `first` and `last` check the boundary lines of a span.
A `where` field locates one line or block by its text.
A missed anchor rejects the program, and the error shows the lines now.

An anchor does not override version checks.
`tx` still rejects a target that includes overlapping later edits.
The checks confirm placement.
They do not check that the replacement code is valid.

## How blocks select a larger piece of text

A line range is useful when you know both endpoints.
A block selector finds a boundary from delimiters, indentation, or
paragraphs.
For example, `tx peek --block brace:20` reads a brace-delimited block near
line `20`.
In a program, `block brace` with a `where` field selects the block that
starts at the located line.

| Selector | Structure |
| --- | --- |
| `brace:N` | A brace-delimited block near line `N`. |
| `bracket:N` | A bracket-delimited block near line `N`. |
| `paren:N` | A parenthesis-delimited block near line `N`. |
| `indent:N` | An indentation block at line `N`. |
| `para:N` | A paragraph at line `N`. |

These selectors work on text without an abstract syntax tree.
They do not understand names, types, or programming-language semantics.
Use a language-aware tool when the task needs that knowledge.

## What a transaction keeps together

A transaction records accepted staged changes as one unit.
It records the actor, intent, script, affected files, and changes.
The script is the `exec` program text.
Use it to trace a change back to the program that made it.
`tx log --json` includes it in the `script` field.
A single-statement program creates a transaction.
A program with several statements groups changes in one transaction.

For a program, `tx` first applies statements to temporary buffer copies.
It accepts those copies only after all statements succeed.
A failed statement therefore cannot leave half the program staged.
This is useful when a code change and its documentation belong together.

## Why undo and commit have different boundaries

Undo reverses the latest staged transaction.
A bare `tx undo` refuses a transaction that another actor staged.
Pass its ID to undo it.
Undo newer staged transactions first, even if they affect separate
files.
Reloads and newer committed changes to the same file can also prevent undo.

Commit writes the current text of selected dirty buffers to disk.
It does not write each transaction as a separate file version.
A selected file can contain changes from several transactions and agents.
This is why a filtered review does not imply a filtered commit.

Atomic staging does not make a disk commit atomic across files.
Each file write is atomic, but a rename failure can interrupt a multi-file
commit.
See [limits and guarantees](limits.md) for the exact boundary.

[rebasing]: images/line-rebasing.svg
