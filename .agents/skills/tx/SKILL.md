---
name: tx
description: >-
  Edit files through the tx transactional CLI instead of direct disk writes.
  Use when editing files in a tx workspace, running parallel agents,
  or supervising edits with tx watch.
---

# Help a person complete a change with tx

`tx` stages text edits in the `.tx/` directory of the workspace.
Source files stay unchanged until `tx commit` writes them.

## Follow the requested workflow

Start from the person's intended result and requested delivery state.
Keep edits staged when the person asks to review them before disk writes.
Commit the required files when the task includes implementation and testing.
Do not add an approval step that the request does not require.

The working sequence is `tx find`, `tx peek`, `tx exec`, `tx commit`.
Use a short `--intent` to explain why each change is needed.
A program is atomic in the staged state, not across disk files at commit.

## Locate and read the target

Use `tx find '<regex>' [path...]` to locate the target.
Its output includes `path@vN` and matching line numbers.
Use `tx peek <path> <start..end>` to read the exact lines.
Search output is trimmed and clipped; do not copy it as file content.
Keep the version with the line numbers from that read.

## Plan the whole change, then send one program

Each tool call costs one model round trip and resends the context.
A planned program replaces many edit calls with one call.

1. Collect every target before the first edit.
   Put several `tx find` and `tx peek` commands in one shell call.
2. Write one `tx exec` program with one statement for each edit.
   One program can change many places in many files.
3. Send it once. Read the reply. Run `tx commit` and the tests once.

Each statement sees the files as they are before the program.
Earlier statements do not move the line numbers of later statements.
Thus all numbered spans can come from the same read.
Use `where` text when one line contains it; it needs no read.
Use one `sub` with several files for a repeated change.
Two statements cannot change the same line; merge them into one.

A rejected program reports each failing statement at once.
Correct all of them and send the program again.
Do not split a planned change into one program for each edit.
Split only when an edit depends on output that you must read first.

## Edit with tx exec

`tx exec` reads an edit program on stdin.
It stages every statement as one transaction, or it stages nothing.
One `tx undo` reverts the whole program.
A line of text can locate a target, so a read is often unnecessary.
See the [guide][exec].

Syntax: `replace`, `delete`, `insert`, `move`, and `sub` open `verb {`.
Each field is `NAME { value }` on one line.
Fields follow in this order: `file`, `target` or `place`, locate
fields, then the payload.
A target is `lines N..N` with `first` and `last`, `line` or
`block KIND` with `where`, or `region` with `from` and `until`.
A place is `before` or `after` a target.
Block kinds are `indent`, `brace`, `bracket`, `paren`, and `para`.
The payload is `with`. `move` ends with a `to` block that holds
`file` and `place`.
`sub` takes `target { all lines }` or a target, `find`, `with`, and
`expect`.
`file` takes several paths, one on each line in a block. The statement
runs once for each file, and each file must match exactly one time.

Move a function and fix an import, with no read:

```text
tx exec --intent "move parse_kv_pairs" <<'TX'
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

Replace a numbered span after a read:

```text
tx exec <<'TX'
replace {
  file { pricing.py@v1 }
  target { lines 147..149 }
  first { taxed = }
  last { return discounted }
  with { return round(total, 2) }
}
TX
```

Rules that models get wrong:

- Write each value raw inside `NAME { value }`, with no quotes and no
  escapes.
- A value of one line uses the one-line form, braces included, as in
  `with { ${1} }`. Use a block when the value is empty, starts with a field
  name and `{`, ends with a space or a tab, ends with ` }`, or
  has a different number of `{` and `}`. A block that holds a value of one
  line, which the one-line form can take, is an error. A value of several
  lines uses a block: `NAME {`, the value lines with the indent of `NAME`
  plus two spaces, then `}`.
- Write each field one time, in the order of the notation.
- Start each field with two spaces.
- Put one empty line between statements, and nowhere else.
- Write words in lowercase. Quote the heredoc delimiter: `<<'TX'`.
- `replace` aligns `with` to the indent of the first target line, or
  refuses. `insert` next to a target adds that indent when the first
  new line has none, and else adds the lines as written. `sub` adds no
  indentation: write it exactly.
- A `sub` statement always needs `expect { N }`.
- Write `@vN` from your read with a numbered span. `tx` accepts the
  span without it only when no edit since the file loaded moved or
  changed those lines.
- A `where` field must locate exactly one line.
- Read the target before an anchored edit. If another agent changed
  it after your read, `tx` rejects the edit with exit code 2.

`tx exec --help` prints the notation.
A rejected program stages nothing.
The reply looks like a Rust compiler error, with one error for each
failing statement. It shows the program line, a caret, and `help:`.
The lines below `help:` are program text. Copy them exactly.
Correct those lines and send the program again. Do not read the file first.
A layout error returns the corrected program. Send that program.
The `OK` response confirms acceptance and reports the new version.
Do not read again only to confirm success.
Use `tx diff` to review the result.
Acceptance does not prove code correctness.

Unrelated edits can move a numbered span without invalidating it.
`tx` rebases the span across later changes.
Overlapping versioned edits conflict instead.

New files need an initial disk entry.
Create an empty file only at a new path; never truncate an existing file.
Then stage the content with an `insert` statement.
Use `before first line` or `after last line` as its place.
This setup step changes disk outside `tx`.

[exec]: https://janbjorge.github.io/tx/exec.html

## Preserve work during recovery

For an edit conflict, read the returned current lines and buffer version.
Check the other transaction's intent before preparing a new program.
Ask the person only if the intended result remains unclear.
Exit code `2` can also mean a failed check or invalid CLI syntax.
Read the error text.

Exit code `4` means the disk file changed externally.
Inspect and preserve needed staged work before running `tx reload <path>`.
Reload discards staged content for the selected files.
A multi-file staged transaction requires all its files in the reload request.
Reapply the required change against the new buffer version.

`tx undo [tx_id]` reverses only the latest staged transaction.
A bare `tx undo` refuses when another actor staged that transaction.
Pass its ID only when you mean to undo that actor's work.
Undo newer staged transactions first, even for separate files.
Undo cannot reverse committed writes.
Reloads or newer committed changes to the same file can also block undo.

Undo advances the buffer version but does not print that version.
Run `tx peek` before a numbered edit of the restored text.
Use the new coordinates and version from that read.

## Share the workspace and finish clearly

Set the same absolute `TX_ROOT` for all participants.
Set `TX_AGENT=<name>` or use `--agent <name>` to identify your work.
Without it, a Claude Code session uses `session-` and the first 8
characters of its session id.
An actor name does not reserve files.

Builds and tests read disk, not staged buffers.
Run `tx commit [path...]` before testing the requested change.
A commit refuses a file that also holds staged edits of another agent.
Wait for that agent, or review the file and run `tx commit --all <path>`.
After a partial I/O failure, inspect status and disk before retrying.

At handoff, explain the result and which checks you ran.
State whether changes remain staged or reached disk.
Report any remaining work or unverified behavior.
A `tx commit` is not a Git commit.

## Get details when needed

Run `tx <command> --help` for flags and examples.
Use `tx status`, `tx diff`, or `tx open <path>` for review.
Add `--qf` to status or diff for editor quickfix output.
Read [enforcement hooks](references/hooks.md) for optional host integration.
The [human guide][guide] explains the complete review and test workflow.

[guide]: https://janbjorge.github.io/tx/workflow.html
