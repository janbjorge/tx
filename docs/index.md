# tx

`tx` is a local transactional text editor for people and coding agents.
It stages file edits in memory so you can review, undo, or export them
before `tx commit` writes them to disk.

An agent often changes several files before you see the first result.
With direct writes, unfinished edits land on disk while you review them.
With `tx`, the agent stages an entire task as one atomic program:

```sh
tx exec --intent "move parse_kv_pairs to parsers.py" <<'TX'
move {
  file { pipeline.py }
  target { block indent }
  where { def parse_kv_pairs( }
  to {
    file { parsers.py }
    place { after last line }
  }
}

sub {
  file { pipeline.py }
  target { all lines }
  find { ^(from parsers import .*)$ }
  with { $1, parse_kv_pairs }
  expect { 1 }
}
TX
```

```text
OK tx#1 line 1: move 4 lines pipeline.py@v2 -> parsers.py@v2 18..21
OK tx#1 line 11: sub 1 substitution in pipeline.py@v2
```

Both files update together in RAM, or neither changes.
Your working files on disk stay untouched until you run `tx commit`.

![Disk stays untouched until tx commit](images/overview.svg)

*Agents stage edits through the daemon. You inspect diffs or watch live
activity, then commit selected files to disk.*

## What it is good for

`tx` suits any task where one or more agents edit local text files.
It works on source code, configuration, and documentation without
language-specific parsers.
You inspect the whole change with `tx diff` or `tx watch` before builds
or editors see it.

It also suits parallel agents working in the same repository.
Each buffer carries a version such as `src/main.rs@v3`.
When another agent inserts lines above your target, `tx` shifts your
saved line numbers to match.
When two edits overlap the same lines, `tx` rejects the second edit
instead of overwriting the first.

## What you gain

One `tx exec` program can edit several files in a single round trip.
All statements succeed together in memory, or none apply.
One `tx undo` reverts the entire transaction.

Every transaction records an actor name and a short `--intent`.
You can filter diffs by file, actor, or transaction ID.
You can also export a unified patch or a tarball of numbered Git patches
without replacing the source files on disk.

`tx` fits into your existing tools.
After `tx commit`, run your normal compiler, test suite, and Git
commands.
People and agents use the same CLI without an MCP server.

## What it is not

`tx` is not an IDE, a language server, or a replacement for Git.
It checks edit placement and expected match counts, not code
correctness.
Builds and tests read disk, so you must commit required files before
running them.

A `tx commit` writes files atomically one at a time, not atomically
across a set of files.
`tx` edits UTF-8 text files on macOS and Linux (or WSL2 on Windows).
Read [limits and guarantees](limits.md) before relying on these
boundaries.

Next: [install and try tx](getting-started.md) walks through a complete
first edit in two minutes.
Then read [edit programs](exec.md) to see all five verbs in action.
