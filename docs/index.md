# tx

Coding agents edit your files directly. By the time you look, several
files have changed. To back out, you must pick through Git. `tx`
puts a staging area between the agent and your disk. Edits land in
memory first. You review and test them, then decide what reaches disk.

![Disk stays untouched until tx commit](images/overview.svg)

## The loop

An agent, or you, stages a change with `tx exec`. Nothing on disk
changes yet. You review it like any other patch:

```sh
tx diff                  # a patch that git apply accepts
tx watch                 # or follow the agent live
tx run -- cargo test     # test the staged edits, disk stays as it is
```

If you like it, write it. If not, drop it:

```sh
tx commit                # write the staged files to disk
tx undo                  # or revert the latest transaction
```

After the commit, your compiler, tests, and Git see normal files.

## Why stage at all

Each `tx exec` is one transaction: all its edits stage, or none do. An
edit names the text it expects at its target. If that text is not
there, `tx` refuses the edit instead of writing in the wrong place.

Several agents can share one repository. Each file has a version, such
as `src/main.rs@v3`. When another agent adds lines above your target,
`tx` shifts your line numbers. It refuses edits that overlap.

The agent writes the edit programs, so you rarely type one. To see the
notation, read [edit programs](exec.md).

## What tx is not

`tx` is not an IDE and does not replace Git. It checks where an edit
lands, not whether the code is correct. A commit writes each file
atomically, but not all files as one unit; see
[limits](limits.md#what-a-transaction-does-not-guarantee).

Next, read [install and try tx](getting-started.md).
