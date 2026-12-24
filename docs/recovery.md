# Recover from conflicts

A rejected edit usually means someone else changed the text first. `tx`
stops the edit and keeps all text. Read the error, fix the cause, then
retry.

## An edit overlaps another change

Two agents read the same function and both replace it. The second program
fails with exit `3`, because its quoted lines are gone. A `start` and `end`
span returns `CONFLICT` (exit `4`) and names the other transaction. Find
who changed the text and why:

```sh
tx log src/main.rs
```

If your change is still needed, read the lines again and submit a new
program. Never retry the stale edit.
If the two changes do not clearly combine, ask the human. See the [buffer
model](concepts.md).

## A check does not match

Quoted lines must be in exactly one place. One bad match rejects the
whole program. The reply has one error per failed call and names the
program line. It lists the line numbers or the closest lines. Copy the lines
as they read now. Then submit the program again. The rules
are in [targets and places](exec.md#targets-and-places).

## A pattern does not match

A `replace` with `find` rejects the whole program when a file has no match,
or when it changes nothing. The `OK` line gives the count in each file. If a
count is not what you expect, run `tx undo`.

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

## Replace the state of another tx version

`tx` does not convert its state. It refuses a database with another schema
version. It also refuses a `.tx/` that came with a clone or a copy.

For your own workspace, commit or undo the staged work with the `tx` that
made it first. Then delete `.tx/` and run `tx init`. Never commit state that
you did not make.

## Check the exit code

Exit `3` means correct the program. Exit `4` means read again. The
[command reference](commands.md#exit-codes) lists all codes.
