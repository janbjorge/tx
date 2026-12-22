# How staged edits work

Your editor shows the old text while `tx` holds the new text. Read this
page when you get a conflict, review changes, or undo a change.

## Why your editor still shows the old text

`tx` loads each file into a buffer in `.tx/`. Edits change the buffer,
never the file on disk, until you run `tx commit`. Run `tx status` to list
buffers that differ from disk and `tx diff` to see the changes. Your
editor reads the disk, so use `tx watch` to follow the staged text.

## How tx checks your edit

An edit quotes the lines that it changes. `tx` looks for them in the staged
buffer, and they must be in exactly one place. Another agent can insert
lines above them, and the edit still lands.

![Quoted lines are found after another agent inserts lines above.][rebasing]

If another agent changed a quoted line, the program fails. Read the current
text, then write a new edit. A `start` and `end` span does not quote its
middle, so `tx` also checks it for edits by other agents. The rules are in
[versions and conflicts](exec.md#versions-and-conflicts). After a disk
change, see [a file changed on disk](recovery.md#a-file-changed-on-disk).

The check covers the old text only, not the new code (see
[limits and guarantees](limits.md)).

## How blocks select a larger piece of text

`tx peek --block brace:20` reads a whole block. It finds the boundary from
delimiters, indentation, or paragraphs. The kinds are `brace:N`,
`bracket:N`, `paren:N`, `indent:N`, and `para:N`. They read plain text and do
not know names, types, or language meaning. Edit programs do not select
blocks. A backtick starts a string over several lines only in JavaScript,
TypeScript, and Go files, which the file name extension identifies.

## What a transaction keeps together

Each `exec` program is one transaction. `tx` stages it only if every
call succeeds, so a failure never leaves half a program staged. One
`tx undo` undoes the whole program. `tx log --json` shows the actor,
intent, files, and program text.

## Why undo and commit have different boundaries

`tx undo` undoes the latest staged transaction. Its rules are in
[finish or recover](commands.md#finish-or-recover). `tx commit` writes the
current text of the selected dirty buffers, not one version per
transaction. A filtered review therefore does not mean a filtered commit.
Each file write is atomic, but a multi-file commit is not. See
[limits and guarantees](limits.md).

[rebasing]: images/line-rebasing.svg
