# Recover from conflicts

A rejected edit usually means someone else changed the text first. `tx`
stops the edit and keeps all text. Read the error, fix the cause, then
retry.

## An edit overlaps another change

Two agents read the same function and both replace it. The second edit
returns `CONFLICT` (exit `4`). The reply names the other transaction and
shows the current lines and version. Find who changed it and why:

```sh
tx log src/main.rs
```

If your change is still needed, submit a new program with the current
version. Never retry the stale edit.
If the two changes do not clearly combine, ask the human. A newer version
number does not settle that. See the [buffer model](concepts.md).

## A check does not match

A `where` field must locate exactly one line. One bad match rejects the
whole program. The reply has one error per failed statement and names the
program line. It shows the lines as they read now. Pick text that
identifies your target. Then resubmit with the current version. The rules
are in [targets and places](exec.md#targets-and-places).

## A substitution fails

A `sub` statement rejects the whole program when its `expect` count is
wrong, the pattern matches nothing, or the replacement changes no line.
The error gives the count found per file and lists the matching lines.
Never remove `expect` to silence an error: it hides the cause. Change the
number only after you confirm which substitutions you want.

## A file changed on disk

`STALE` (exit `4`) means a disk file differs from its stored baseline at
commit time. An editor may save it while an agent holds staged edits.
`tx` refuses to overwrite the outside change. Save what you need before
you reload:

```sh
tx diff src/main.rs
tx diff > ../staged-before-reload.patch
```

The second command saves the whole workspace diff. To share it, see
[send a patch](workflow.md#send-a-patch-instead).

`tx reload` replaces staged content with disk content. It also blocks undo
of older transactions that depend on the dropped history.

```sh
tx reload src/main.rs src/config.rs
```

A transaction that touched several files needs all of them in the request.
`tx` rejects a partial reload. Without paths, `tx reload` drops every open
buffer. After a reload or an outside change, older versions are stale.
Read again. Then reapply the edit on the new versions.

## A commit fails during a disk write

A rename error can leave earlier files written and later files staged.
Then `tx undo` refuses that transaction. Run `tx status` to find the
dirty buffers that remain. Compare the disk files with your intent. Fix
the I/O problem, then commit the rest. See
[what a transaction does not guarantee](limits.md#what-a-transaction-does-not-guarantee).

## The watch client stops or a command crashes

Staged content lives in `.tx/state.db`, not in your terminal. Closing
`tx watch` discards nothing. Reopen the view with the same session name:

```sh
tx watch --session review
```

A failed save exits `5` and keeps no changes. Check disk space and
permissions on `.tx/`. After a crash, see the
[persistence limits](limits.md#persistence-has-a-crash-window).

## Upgrade the state of an older tx

A new `tx` refuses a `.tx/` with no record of its origin. An older `tx` made
it, or it came with a clone or a copy.

For your own workspace, commit or undo the staged work with the old binary
first. Then delete `.tx/` and run `tx init`. Never do this for state that you
did not make.

## Check the exit code

Exit `3` means correct the program. Exit `4` means read again. The
[command reference](commands.md#exit-codes) lists all codes.
