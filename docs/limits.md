# Limits and guarantees

`tx` verifies edit placement and controls when source files change.
It does not prove that the resulting code is correct.

## What tx guarantees

- Successful staged edits leave the source files unchanged on disk.
- A failed batch does not apply a subset of its edit operations.
- Versioned edits reject overlapping later changes.
- A commit checks selected files for external changes before it writes.
- Each source file write uses a temporary file and an atomic rename.

These guarantees apply to operations through `tx`.
Other tools can still write directly to the same files.

## What a transaction does not guarantee

A transaction groups staged edits in memory.
It is not a database transaction across disk files.

An I/O failure during commit can leave earlier files written.
`tx` records those completed writes and keeps remaining changes staged.
Inspect the result before you retry.

Disk checks do not lock out external editors.
Avoid concurrent external writes while a commit runs.

## Persistence has a crash window

The daemon saves state asynchronously to SQLite.
A normal shutdown flushes pending writes.
A crash can lose recent changes that the database does not yet contain.

Use export when you need a separate artifact.
Check persistence warnings in `tx status`.
The cache database does not replace Git history or backups.

## File-agnostic does not mean binary editing

`tx` operates on text lines.
It does not parse a programming language's syntax tree.
Text substitutions do not resolve symbols or references.

Search skips files larger than 8 MiB.
It also skips files whose sampled prefix contains a NUL byte.
A missing search result does not prove that the text is absent.

## New files need an initial disk entry

The current workflow edits existing files.
Create an empty file before you insert its initial content.
This setup step changes disk outside `tx`.

Do not use a truncating shell command on an existing file.
See your shell's file-creation options when you prepare a new path.

## Builds and tests use disk

Compilers and test runners cannot see staged buffers.
Commit the required files before you run them.
A path-limited commit includes every agent's changes in those files.

## Platform and scope

`tx` requires Unix domain sockets.
Use Linux or macOS; `tx` does not support native Windows.

The daemon coordinates one local workspace.
It does not synchronize edits between machines.
Use exported patches or Git to transfer reviewed work.

`tx` does not require an MCP server.
Agents use the same CLI as human operators.
