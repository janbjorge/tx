# Command reference

Look up syntax here.
For a full review and test cycle, read the [workflow guide](workflow.md).
Run `tx <command> --help` for the flags of your version.

## Global options

| Option | Environment | Purpose |
| --- | --- | --- |
| `--root <path>` | `TX_ROOT` | Workspace root. |
| `--agent <name>` | `TX_AGENT` | Transaction actor. |
| | `TX_EXEC_STDIN_TIMEOUT` | Seconds `exec` waits for stdin (default 5, `0` waits forever). |

Without `--root`, `tx` searches upward for the nearest `.tx/`.
Outside a workspace, every command except `tx init` exits `2`.
Paths are relative to the workspace root.
`tx` refuses paths inside `.tx/`.
`tx exec` and `tx commit` refuse paths inside `.git/` and `.claude/`.
Edit those files with your editor.
A nested `.tx/` starts a separate workspace.

Without an actor name, a Claude Code session uses `session-` and the first 8
characters of its session id.
Otherwise the actor is `agent`.

## Initialize a workspace

```text
tx init
```

This creates `.tx/state.db` and a `.tx/.gitignore` that ignores the directory.
It sets `.tx/` to mode `0700` so other users cannot read staged text.
It records the inode of `.tx/`. `tx` refuses a `.tx/` that came with a clone
or a copy. Delete it and run `tx init`.

## Name many targets in one call

Each call costs an agent a full turn, so name everything you need at once:

```sh
tx peek src/lib.rs:1-40,90-120 src/main.rs:brace:30 Cargo.toml
tx outline src/lib.rs:40,90 src/main.rs
tx log src/ Cargo.toml
tx diff --tx 14 --tx 12
tx undo 14 12
tx commit src/ Cargo.toml
```

The lines of a file follow its path and a colon, with commas between:

| Write | To read |
| --- | --- |
| `a.rs` | the file |
| `a.rs:40` | line 40 |
| `a.rs:40-80` | lines 40 to 80, both included |
| `a.rs:1-9,40-80` | both ranges |
| `a.rs:brace:40` | the brace block at line 40 |

Bad lines stop the call before it reads anything. A missing file does
not stop the others, and the exit code is the highest one.
A file whose name has no letter needs `./`, as in `tx peek ./40`.

In `log`, `diff`, `commit`, and `reload`, a directory means the files
below it.
`find` takes one regex, and `a|b` finds both.
`run` takes one command, and `sh -c 'a && b'` runs both.

## Find and read

Use `find` to locate text and `peek` to read it.
Copy the lines to change from the read into your edit.

```text
tx find <regex> [path...] [-i] [-g GLOB] [-A N] [--max N]
tx peek <path>[:<lines>]...
tx outline <path>[:<line>,...]...
tx ls [path...] [--match REGEX] [--max N]
```

`find` returns 50 matches by default.
`-i` ignores case.
`-g '*.rs'` keeps the files that match the glob, and `-g '!*.rs'` drops them.
`-A 3` also shows the 3 lines after each match, as `LINE|TEXT`.
`find` trims its output, so do not copy it as file content.
Lines count from 1.
The [buffer model](concepts.md#how-blocks-select-a-larger-piece-of-text) lists
the block kinds.

`outline` shows a file as closed indent folds.
`tx outline a.rs:40,90` opens the folds at those lines.

`ls` prints one `path@vN` line per file and exits `1` on none.
The suffix `dirty` marks staged edits, and `new` marks a staged new file.
A file with a staged deletion is absent. `tx status` marks it with `D`.

A path of `-` reads the lines that `find` and `ls` print:

```text
tx find <regex> | tx peek -          # each hit with 3 lines of context
tx ls --match <regex> | tx find <regex> -
```

## Edit with a program

Use `exec` for every edit.
It stages changes in buffers and leaves disk files alone.

```text
tx exec [--intent TEXT] [--diff] < program
```

`tx exec --help` prints the short notation page.
`tx help <call>` prints the details of one call, such as `tx help move`.

`--intent` records the reason.
`--diff` adds the full diff to the report.
The [edit program guide](exec.md#run-a-program) covers quoting, conflicts,
and errors.

## Inspect

```text
tx status [--json]
tx log [path...] [--limit N] [--by <agent>] [--json]
tx agents [--json]
tx diff [path...] [--tx <id>]... [--by <agent>]
```

`log` returns 20 transactions by default, for all files unless you give
paths. Paths that no transaction touched print `no transactions`.
Check it before you edit a shared file.

A commit keeps only the newest 1000 finished transactions, and at most
50 MiB of their programs and diffs.
`diff --tx` fails for a transaction that `.tx/state.db` dropped.
`diff --by` skips files that a later commit wrote.
It can still depend on other actors' changes, so check the base before you
apply it as a patch.

## Finish or recover

```text
tx undo [tx_id...]
tx commit [path...] [--all] [--json]
tx reload [path...]
```

**Undo** takes your latest staged transaction, or the ones with the given IDs.
Pass an ID to undo a transaction of another actor.
It refuses when a newer transaction edits one of the same files. The error
names that transaction. Pass both IDs to undo both.
With many IDs, it undoes all of them or none.
It also refuses when a commit already wrote one of its files.
The file gets a new version; see
[versions](exec.md#versions-and-conflicts).

**Commit** writes staged text to disk so builds and tests can read it.
It does not create a Git commit.
It writes whole files, so it refuses a file with another actor's staged edits
and writes nothing.
The error names those transactions.
`--all` writes such a file with every actor's edits.

Without paths, commit selects the dirty files where you staged edits.
A directory selects those files below it.
Each file is atomic, but several files are not: see
[limits](limits.md#what-a-transaction-does-not-guarantee).

**Reload** discards staged text for the selected files, or all loaded
buffers. That includes the edits of other actors.
Preserve needed work first: see
[recovery](recovery.md#a-file-changed-on-disk).

## Build on staged edits

```text
tx run -- <cmd>...
```

`run` runs a command on the disk files plus your staged edits, for example
`tx run -- cargo test`.
The view holds the files that your actor staged.
`tx run` names the actor on stderr.
The exit code is the command's, or 128 plus the signal number.
If `tx` cannot set up the view, it prints `tx error:` and exits `5`.
It does the same with `STALE` when a file changed on disk after you staged
it.
See the [run guide](run.md#how-it-works).

## Watch and integrate

```text
tx watch [--follow <agent>]
tx hook [--enforce]
```

`watch` gives a live review; the [watch guide](watch.md) covers keys.
The [agent guide](agents.md) explains hooks and shared workspaces.

## Exit codes

Codes `0` and `1` print to stdout, like grep.
Other codes print to stderr.
With several failures in one program, the code is the first error's.

| Code | Meaning |
| --- | --- |
| `0` | Success. |
| `1` | `tx find` found no match, or `tx ls` found no file. |
| `2` | Command-line error: unknown flag, bad argument or regex, path inside `.tx/`, no workspace, or a `.tx/` from a clone or a copy. `tx` ran no request. |
| `3` | The program failed: bad syntax, a failed selection or check, or a missing file. Correct it and run it again. |
| `4` | `CONFLICT` or `STALE`: something changed after your read. Read the file again and retry. |
| `5` | I/O failure, such as a failed save or write: report it. |
