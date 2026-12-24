# Edit programs

`tx exec` is how you edit files with `tx`. You send a short program on
stdin. `tx` stages all of it as one transaction, or none of it. Files on
disk stay unchanged until `tx commit`, as
[Concepts](concepts.md#why-your-editor-still-shows-the-old-text) explains.
One `tx undo` undoes the whole program.

A program looks like Python, but `tx` reads it and never runs it. It has no
variables, loops, comments, or imports. You quote the lines that you want to
change, so you often skip a separate read.

## Run a program

Quote the heredoc delimiter (`<<'TX'`) so the shell leaves `$` and
backslashes alone.

```text
tx exec [--intent <INTENT>] [--root <ROOT>] [--agent <AGENT>] [--diff] < program
```

- `--intent` records why you made the change in `tx log` and `tx watch`.
- `--diff` prints the full unified diff, not the compact boundary view.
- `tx exec --help` prints the short notation page.
- `tx help <call>` prints the details of one call, such as `tx help move`.

If no program arrives within 5 seconds, `tx exec` exits 2. A forgotten
heredoc then does not hang.

```sh
tx exec --intent 'clamp the rate' <<'TX'
replace(
    file="pricing.py",
    old=r"""
  taxed = subtotal * rate
  return taxed
""",
    new=r"""
  clamped = max(rate, 0.0)
  taxed = subtotal * clamped
  return round(taxed, 2)
""",
)
TX
```

A program is one or more calls, and it ends with its input. `tx` refuses a
program that is cut inside a call or a block. A program that is cut between
two calls stages the calls that arrived, so check one `OK` line per call.

## Quote code in blocks

A block opens with `r"""` at the end of the argument line. The code starts
on the next line. The block ends at the first line that starts with `""",`.
All other quotes are code, and a backslash is a backslash.

The text is exact. Copy old lines with their indent, and give each new line
its file indent. `tx` never reindents. An empty line in a block is an empty
line.

If a line of the code starts with `""",`, write `r'''` and `'''` around it.
A block cannot hold code that needs both forms.

## The calls

Arguments are always named, and always in the order shown.

### replace

`replace` has two forms. The arguments name the form, and one call cannot
mix them.

```text
replace(file, old, new)          put new lines in the place of the old lines
replace(file, find, new)         replace each match of a regular expression; the
                                 reply says how many
```

With `old`, you change whole lines that are in exactly one place. `start` and
`end` can take the place of `old`. The first program above uses this form.
With `find`, you change every match of a pattern. `$1` is a group only with
`find`. With `old`, it is plain text.

![replace swaps a target span with new lines](images/verb-replace.svg)

![replace with find changes every match across files](images/verb-replace-matches.svg)

```text
replace(
    files=["normalize.py", "routes.py"],
    find=r"""\bnormalize_slug\b""",
    new=r"""canonicalize_slug""",
)
```

- With `find`, `files=["a.py", "b.py"]` can take the place of `file`.
- With `find`, `find` and `new` each stand on one line with their quotes.
- `find` matches line by line, like `tx find`. Escape
  `. ( ) [ ] { } * + ? ^ $ | \` with a backslash for literal text.
- In `new`, use `$1` or `${name}` for groups and `$$` for a dollar sign.
  Write `${1}_x` to end a group number before text. `\1` is refused, and so
  is a group that the pattern lacks, such as `$HOME`.
- Each file must have a match. The reply gives the count in each file, so
  check it.
- A pattern is textual. It also matches inside comments and strings.

### delete

`delete(file, old)` removes the lines. This example uses `start` and `end`
in the place of `old`.

![delete removes the target and shifts later lines up](images/verb-delete.svg)

```text
delete(
    file="legacy.py",
    start=r"""
def _old_helper(value):
""",
    end=r"""
  return cleaned.lower()
""",
)
```

### insert

`insert(file, after, new)` adds lines and changes none. Write `before` to
put them above the quoted lines. Write `at="top"` or `at="bottom"` for an
edge of the file, also in an empty file.

![insert adds new lines without deleting lines](images/verb-insert.svg)

```text
insert(
    file="parsers.py",
    after=r"""
import csv
""",
    new=r"""
import json
""",
)
```

### move

`move(file, old, after)` takes lines to another place in the same file.
`before` and `at` work as in `insert`. To move to another file, add `to`
before the place. You do not quote the moved text a second time.

![move transfers lines to another place or file](images/verb-move.svg)

```text
move(
    file="pipeline.py",
    start=r"""
def parse_kv_pairs(line):
""",
    end=r"""
  return dict(p.split("="))
""",
    to="parsers.py",
    at="bottom",
)
```

Blank lines move only if a block holds them.

### create

`create(file, new)` makes a new file. No file can have the path, on disk or
in an earlier staged `create`. `tx commit` makes missing directories.

```text
create(
    file="src/slug.py",
    new=r"""
def slugify(text):
    return text.lower().replace(" ", "-")
""",
)
```

Until the commit, the new file is a staged buffer. `tx peek` and later
programs see it. The same program cannot edit it, so put all lines in the
`create`.

### delete_file and rename_file

`delete_file(file)` removes a whole file. `rename_file(file, to)` gives a
file another path, and no file can have that path yet.

```text
delete_file(
    file="src/old_slug.py",
)
rename_file(
    file="src/text.py",
    to="src/text/case.py",
)
```

The disk changes at `tx commit`, which writes new files before it removes
old ones. Until then, `tx undo` takes the call back, and `tx run` shows the
tree with the change. A renamed file keeps its bytes and its mode.

No other call of the program can edit that file. To rename and edit a file,
send two programs. Uses of the old name do not follow; fix them with
`replace` in the same program.

`tx` refuses the call if another agent has staged edits in the file, or if
the path is a symlink.

## Targets and places

| Argument | Selects |
| --- | --- |
| `old` | The quoted whole lines, in exactly one place. |
| `start`, `end` | From `start` down to the first `end` below it, with both. |
| `after`, `before` | The place next to the quoted lines, in exactly one place. |
| `at` | The top or the bottom of the file. |

Zero or several places fail. The error lists the line numbers or the closest
lines, and says what to add. A line that you add to `old` is part of the
edit. In `replace`, write it in `new` too. To delete lines that are in
several places, use `replace` and keep the added line in `new`.

A path is a plain `"..."` with no version. No call takes a line number.

### Versions and conflicts

Programs have no versions. Your quoted lines must match the staged text. If
another agent changed them, the program fails with exit code `3`. Read the
lines again.

A `start` and `end` span does not quote its middle. `tx` checks the span for
edits by other agents since your last read. A hit fails with exit code `4`.
This check can miss a change in two cases:

- You never read the file.
- You read another part of the file after the change.

## Plan for one request

Each agent call costs a round trip. Read every target first. Then send one
program for the whole task.

Every call sees the files as they were before the program. So the order of
calls does not matter. Two calls that change the same line, or insert at one
place, reject the program.

Split the work only when a later edit depends on text you must read first.

## Results, errors, and exit codes

Success prints one `OK` line per call, with the transaction ID, program
line, and new buffer version, plus boundary context:

```text
OK tx#1 line 1: replace pricing.py@v2 2..4 (+3 -2)
1|def total(subtotal, rate):
2|  clamped = max(rate, 0.0)
  ... (1 line)
4|  return round(taxed, 2)
5|def format_usd(amount):
```

A `replace` with `find` gives the count in its `OK` line, such as
`replace a.py@v2: 1 match` or `3 matches (a.py 2, b.py 1)`.

If a call fails, `tx` stages nothing. Errors point to the program lines and
say what to write. `tx` stops at the first syntax error. In a program with
correct syntax, it reports every failing call at once.

The exit codes are `0` for staged, `3` for a failed program, and `4` for a
conflict. [Exit codes](commands.md#exit-codes) lists every case.

## What version 0 leaves out

One call cannot edit several files, except `replace` with `files`. A pattern
cannot stay inside one function. No call selects a block by its first line.
No call renames or deletes a directory. The [decision record][adr] explains
the design.

[adr]: https://github.com/janbjorge/tx/blob/main/docs/adr/0011-edit-programs-use-a-strict-notation.md