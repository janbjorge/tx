# Review edits before they reach your files

Coding agents usually write directly to disk. Parallel edits can overwrite
each other. An incomplete change can break a build before you review it.

`tx` separates file edits from disk writes. Agents stage changes in a local
daemon. You inspect the changes, undo mistakes, and commit when ready.

`tx` is a transactional file editor for coding agents and humans.
It uses the same commands for source code, configuration, and text.

![Only tx commit writes staged changes to source files.][commit-boundary]

## What changes with tx

- **Stage first.** Edit buffers in memory without changing source files.
- **Keep useful coordinates.** Reuse line numbers after unrelated edits.
  `tx` adjusts the target and rejects overlapping changes.
- **Review together.** Follow agent activity in `tx watch`.
  Each transaction records an agent name and an intent.
- **Choose when to write.** Run `tx commit` to write staged files.
  Export a patch when someone else needs to apply the work.

## Start with one edit

[Install and try tx](getting-started.md) gives you a complete example.
It starts with a small text file and ends with a reviewed disk write.

If you already use `tx`, choose a task:

- [Review, undo, commit, or export changes](workflow.md).
- [Coordinate multiple coding agents](agents.md).
- [Recover from a conflict or an external disk change](recovery.md).
- [Inspect staged files in your terminal or editor](watch.md).

## Understand the design

The [buffer model](concepts.md) explains versions, anchors, and rebasing.
The [architecture guide](architecture.md) explains the five Rust crates
and follows an edit request through them.

## Know the boundary

`tx` does not replace Git, a compiler, or a language-aware refactoring
tool. It checks where an edit applies, not whether the new code is correct.

Builds and tests read disk files. Commit the required files before you
test them. A `tx commit` does not create a Git commit.

Read [limits and guarantees](limits.md) for commit failures, persistence,
platform support, and file handling.

These pages describe the `main` branch.
Use `tx <command> --help` for the flags in your installed version.

[commit-boundary]: images/commit-boundary.svg
