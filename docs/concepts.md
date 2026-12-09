# Buffers, versions, and transactions

`tx` needs more than a line number to apply a concurrent edit safely.
It combines a buffer version, a target range, and optional text anchors.

## A buffer separates staged content from disk

When `tx` loads a file, it keeps its content and disk hash.
Edits change the buffer in memory.
The source file remains unchanged until commit.

A dirty buffer differs from its disk baseline.
`tx diff` shows that difference.
`tx status` lists dirty buffers.

## A version gives line numbers context

The target `src/main.rs@v3` refers to coordinates from buffer version `3`.
It does not request the historical file content.
`tx` maps those coordinates to the current buffer.

Each applied change records a `LineDelta`.
The record includes its position, old length, new length, actor, and
transaction ID.

For each change after the supplied version:

- A change above the target shifts its line numbers.
- A change below the target leaves its line numbers unchanged.
- A change that overlaps the target rejects the edit.

For example, an agent reads lines `10..12` at version `1`.
Another agent inserts two lines above them.
The first agent can still submit `10..12` with `@v1`.
`tx` maps that range to `12..14`.

If the other agent changed line `11`, the first edit conflicts.
`tx` cannot decide which code the agents intend.

## Anchors check text at the target

`--start` and `--end` check the boundary lines of a span.
`--match` checks a block or insertion anchor.
The line must contain the supplied text.

If an anchor misses, `tx` searches within two lines.
It adjusts the target only when there is one matching line.
The response reports the adjustment.

An anchor adjustment does not override version checks.
`tx` rejects a target that includes overlapping later edits.

## Blocks describe text structure

Block selectors use delimiters, indentation, or paragraph boundaries:

| Selector | Structure |
| --- | --- |
| `brace:N` | A brace-delimited block near line `N`. |
| `bracket:N` | A bracket-delimited block near line `N`. |
| `paren:N` | A parenthesis-delimited block near line `N`. |
| `indent:N` | An indentation block at line `N`. |
| `para:N` | A paragraph at line `N`. |

These selectors do not use an abstract syntax tree.
They do not understand names, types, or language semantics.
See the [addressing decision][addressing] for this tradeoff.

## A transaction groups changes

An edit command creates a transaction.
`batch` and multi-file `sub` can group several changes in one transaction.
The transaction records the actor, intent, affected files, and changes.

A batch first applies operations to temporary buffer copies.
The workspace accepts those copies only after all operations succeed.
This gives all-or-nothing behavior in memory.

## Undo and commit have different boundaries

Undo reverses only the latest staged transaction.
Undo newer staged transactions first, even when they affect separate files.
Reloads and newer committed changes to the same file can also prevent undo.

Commit writes the current dirty buffers to disk.
It does not write each transaction as a separate file version.
A selected file can contain changes from several transactions.

Atomic staging does not imply an atomic multi-file disk commit.
See [limits and guarantees](limits.md).

[addressing]: adr/0002-edits-target-verified-spans-and-universal-blocks-with-no-ast.md
