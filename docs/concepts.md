# How staged edits work

Your editor shows the old text while `tx` holds the new text. Read this
page when you hit a conflict, a review, or an undo.

## Why your editor still shows the old text

`tx` loads each file into a buffer in `.tx/`. Edits change the buffer,
never the file on disk, until you run `tx commit`. Run `tx status` to list
buffers that differ from disk and `tx diff` to see the changes. Your
editor reads the disk, so use `tx watch` to follow the staged text.

## Why line numbers need a version

An agent reads lines `10..12`. Another agent then inserts two lines above.
The same text now sits at `12..14`, so a bare line number no longer says
which text the first agent meant.

`src/main.rs@v3` fixes this. It says the line numbers came from buffer
version 3, and `tx` maps them to the current buffer. This is rebasing. An
edit that names an older version still lands correctly.

![Two inserted lines move the same target from 10..12 to 12..14.][rebasing]

A change below the target does not move it. A change that overlaps the
target is a conflict: read the current text, then write a new edit.
Without a version, `lines N..N` works only if no edit has moved the target.
Syntax is in [versions and conflicts](exec.md#versions-and-conflicts).
After a disk change, see [a file changed on disk](recovery.md#a-file-changed-on-disk).

## How anchors check the intended text

A version fixes coordinates. An anchor checks the text there. A `first`
field with `timeout` passes when the first line of the span contains
`timeout`. `last` does the same for the last line. A missed anchor rejects
the program and shows the current lines. Anchors do not validate the new
code; see [limits and guarantees](limits.md).

## How blocks select a larger piece of text

A block selector finds its boundary from delimiters, indentation, or
paragraphs. Example: `tx peek --block brace:20`. In a program, `block
brace` with a `where` field selects the block that starts at that line.
The kinds are `brace:N`, `bracket:N`, `paren:N`, `indent:N`, and `para:N`.
They read plain text and do not know names, types, or language meaning.

## What a transaction keeps together

Each `exec` program is one transaction. `tx` stages it only if every
statement succeeds, so a failure never leaves half a program staged. One
`tx undo` reverts the whole program. `tx log --json` shows the actor,
intent, files, and program text.

## Why undo and commit have different boundaries

`tx undo` reverses the latest staged transaction; its rules are in
[finish or recover](commands.md#finish-or-recover). `tx commit` writes the
current text of the selected dirty buffers, not one version per
transaction. A filtered review therefore does not mean a filtered commit.
Each file write is atomic, but a multi-file commit is not. See
[limits and guarantees](limits.md).

[rebasing]: images/line-rebasing.svg
