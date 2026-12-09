# Recover from conflicts

A rejected edit protects existing work.
Read the error before you retry.
Different failures need different recovery steps.

## An edit overlaps another change

`CONFLICT` returns exit code `2`.
The response identifies the conflicting transaction and shows current
lines with their buffer version.

1. Read the returned viewport.
2. Check the other transaction's intent with `tx log`.
3. Decide whether your change still applies.
4. Submit a new edit with the current version and anchors.

Do not retry the same stale edit without checking its target.
The [buffer model](concepts.md) explains overlap detection.

## An anchor does not match

An anchor checks text on a target line.
`tx` can adjust a missed anchor to a unique match within two lines.
The `OK` response reports this adjustment.

A missing or ambiguous match rejects the edit.
Use the returned lines to choose a more specific anchor.
An anchor adjustment cannot bypass an overlapping change.

## A substitution fails

`tx sub` rejects the full transaction in these cases:

- `NO MATCH`: a target has no match.
- `MISMATCH`: the substitution count differs from `--expect`.
- `NO CHANGE`: the replacement changes no line.

Check the pattern, target files, and expected count.
Do not remove `--expect` only to make a failed command succeed.
First confirm which substitutions you intend.

## A file changed on disk

`STALE` returns exit code `4`.
Another tool changed a file while `tx` held staged edits.
`tx` refuses to overwrite the external content.

Inspect the staged change and preserve it if needed:

```sh
tx diff src/main.rs
tx export --patch > ../staged-before-reload.patch
```

Inspect the disk file with your editor.
For a transaction that affects only this file, reload it:

```sh
tx reload src/main.rs
```

A multi-file staged transaction needs all its files in the reload request.
`tx` rejects a partial reload of such a transaction.
Preserve the changes first, then pass every affected path together.

Reload discards staged content for the selected files.
It also prevents undo of older transactions that depend on that content.
Reapply the required change against the new buffer version.

## A commit fails during a disk write

An I/O error can occur after earlier file writes succeed.
A multi-file commit is not an all-or-nothing disk transaction.

1. Read the error.
2. Run `tx status` to inspect the remaining dirty buffers.
3. Compare disk files with your intended result.
4. Fix the I/O problem.
5. Commit the remaining files.

## The daemon or watch client stops

A normal daemon shutdown flushes saved state.
The next request restores it.
An abrupt crash can lose changes that SQLite does not yet contain.

`tx watch` reconnects and requests a complete state snapshot.
Use the same `--session` name to restore that view's saved state.

If `tx status` reports a persistence warning, preserve important staged
work with an export before you stop the daemon.
Check available disk space and permissions for its cache directory.

## Check the exit code

See the [command reference](commands.md#exit-codes).
CLI argument errors can also return `2` before a request reaches the
daemon. Read stderr before you treat every `2` as an edit conflict.
