# Edit programs

`tx exec` is how you edit files with `tx`. You send a short program on
stdin. `tx` stages all of it as one transaction, or none of it. Files on
disk stay unchanged until `tx commit`, as
[Concepts](concepts.md#why-your-editor-still-shows-the-old-text) explains.
One `tx undo` reverts the whole program.

Six verbs cover every edit: `replace`, `delete`, `insert`, `move`, `sub`,
and `create`. Text can locate most targets, so you often skip a separate
read.

## Run a program

Quote the heredoc delimiter (`<<'TX'`) so the shell leaves `$` and
backslashes alone.

```text
tx exec [--intent <INTENT>] [--root <ROOT>] [--agent <AGENT>] [--diff] < program
```

- `--intent` records why you made the change in `tx log` and `tx watch`.
- `--diff` prints the full unified diff, not the compact boundary view.
- `tx exec --help` prints the full notation.

If no program arrives within 5 seconds, `tx exec` exits 2. A forgotten
heredoc then does not hang.

## The six verbs

Write the statements in a row and end the program with an `end` line.

### replace

`replace` swaps a target with the lines in `with`. Lines outside the target
stay unchanged.

![replace swaps a verified target span with new lines](images/verb-replace.svg)

```text
replace
  file
    | pricing.py@v1
  target
    | lines 2..3
  first
    | taxed = subtotal * rate
  last
    | return taxed
  with
    |   clamped = max(rate, 0.0)
    |   taxed = subtotal * clamped
    |   return round(taxed, 2)
end
```

`tx` writes `with` exactly as written, in every verb. It never reindents.
Give each new line its file indent.

### delete

`delete` removes the target and shifts later lines up. It has no `with`.

![delete removes the target and shifts later lines up](images/verb-delete.svg)

```text
delete
  file
    | legacy.py
  target
    | block indent
  where
    | def _old_helper(
end
```

Decorators, attributes, and comments above a block stay. To remove them
too, delete the `lines N..N` span from a read.

To cut a Markdown section or config stanza, use `target | region` with `from`
and `until`. The `until` line stays in the file.

### insert

`insert` adds the lines in `with` at a place. It changes no existing line.
Use it for imports, new functions, or an empty file.

![insert adds new lines at a place without deleting existing lines](images/verb-insert.svg)

```text
insert
  file
    | parsers.py
  place
    | after line
  where
    | import csv
  with
    | import json
end
```

A place is `before` or `after` any target: `line`, `block KIND`,
`lines N..N`, or `region`. It can also be a file edge, `before first line`
or `after last line`, with no `where`.

### move

`move` cuts a target and inserts it at a place in the same file or another
file. The program never repeats the moved text. This saves tokens and
avoids typos.

![move transfers a target block to another place or file](images/verb-move.svg)

```text
move
  file
    | pipeline.py
  target
    | block indent
  where
    | def parse_kv_pairs(
  to
    | parsers.py
  place
    | after last line
end
```

Fields before `to` describe the source. `to` names the destination file, even
in a move inside one file, and the place after it says where. `move` takes
exactly one source file. To keep decorators or doc comments, move the
`lines N..N` span.

### sub

`sub` replaces each regex match of `find` with `with` inside a scope. It
checks the total count against `expect`.

![sub replaces regex matches across files and verifies the exact count](images/verb-sub.svg)

```text
sub
  file
    | normalize.py
    | routes.py
  target
    | all lines
  find
    | \bnormalize_slug\b
  with
    | canonicalize_slug
  expect
    | 3
end
```

- `sub` needs `expect`. `expect` counts across all listed files together. A
  different count rejects the program.
- `find` is a regex that matches line by line, like `tx find`. Escape
  `. ( ) [ ] { } * + ? ^ $ | \` with a backslash for literal text.
- `with` is always one line. Use `$1` or `${name}` for groups and `$$` for a
  dollar sign. Write `${1}_x` to end a group number before text. A group
  the pattern lacks is an error.
- `sub` is textual. It also matches inside comments and strings unless
  your pattern excludes them.

The scope is `all lines` or any single-file target. A `block` scope changes
matches only inside that block. A `line` scope with no `where` means the one
line that `find` matches. `tx` refuses if `find` matches several lines.

### create

`create` makes a new file from `with`. Give one path, with no version. No
file can have the path, on disk or in an earlier staged `create`. `tx commit`
makes missing directories.

```text
create
  file
    | src/slug.py
  with
    | def slugify(text):
    |     return text.lower().replace(" ", "-")
end
```

Until the commit, the new file is a staged buffer. `tx peek` and later
programs see it. The same program cannot edit it, so put all lines in the
`create`.

## Targets and places

Four targets select lines in `replace`, `delete`, `move`, and scoped `sub`:

| Target | Fields | Selects |
| --- | --- | --- |
| `line` | `where` | The one line with this literal, case-sensitive text. |
| `block KIND` | `where` | The block that starts at the one `where` line. [Concepts](concepts.md#how-blocks-select-a-larger-piece-of-text) lists the kinds. |
| `lines N..N` | `first`, `last` | A 1-based span from a read. `first` and `last` verify its boundary lines. |
| `region` | `from`, `until` | From the `from` line down to the line above the next `until` line. |

Zero or several matches fail. If several lines contain the `where` text,
`tx` takes the one line whose whole text equals it, apart from edge spaces.
`tx` also adds a `note:`. The `from` field follows the same rule.

### Versions and conflicts

Write `PATH@vN` in `file` to pin a read. A span (`lines N..N`) moves with its
text when another edit adds or removes lines above it. Overlapping edits fail
with exit code `4`. Without a version, `tx` uses the span as written if
no edit has changed those lines since the file loaded. Otherwise it refuses
with exit code `3` and asks for the version.

`tx undo` gives the file a new version, but a pinned older version stays
valid. An edit that names the pre-edit version still lands correctly.

Text targets (`line`, `block`, `region`) run against the current buffer.
They check for edits by other actors since your version, or since your last
read. For a `block` or `region`, a deletion right below the lines also
conflicts, because it can cut the last lines of the block.

### Several files in one statement

`replace`, `delete`, `insert`, and `sub` take several paths in `file`, one per
text line. Each path must match once, or the program fails with exit code
`3` and names the file. For several edits in one file, write separate
statements.

## Plan for one request

Each agent call costs a round trip. Read every target first. Then send
one program for the whole task.

Every statement sees the files as they were before the program. So no
statement shifts the line numbers of another. Order does not matter. Two
statements on the same line, or two inserts at one place, reject the
program.

Split the work only when a later edit depends on text you must read first.

## The rules

The notation has one spelling for each meaning. `tx` infers and repairs
nothing. A wrong form is an error that says what to write. A path is
`src/a.py`, or `src/a.py@v3` for a span.

| Of | Rule |
| --- | --- |
| Lines | A line is a verb, a field, text, `end`, or blank. Anything else is an error. Leading spaces and tabs do not count. |
| Program | Statements, then `end` alone on its line. Without `end` nothing is staged, because the program may be cut off. |
| Verbs and fields | Each stands alone on its line. Text after it is an error. |
| Text | Starts with `| `. All after it is exact: spaces, tabs, braces, quotes, `$`, `\`, and `|` are text. `|` alone is an empty line. Trailing spaces stay. |
| Blank lines | They do not count between statements, between fields, or around `end`. Between two text lines of one field they are an error. Write `|`. |
| Empty value | An empty `with` is one empty line, and in `sub` an empty replacement. An empty `first` or `last` checks that the line has no text. An empty `where`, `from`, `until`, or `find` is an error. |
| Order | Fields follow the synopsis order and appear once. In `move`, `where` may appear on both sides of `to`. |
| Counts | `with` has one or more lines, but exactly one in `sub`. `file` has one or more paths, but exactly one in `move` and `create`. |
| Words | Verbs, field names, target and place words, and `@v` are lowercase. The notation has no comments. Use `--intent` for the reason. |
| Line ends | Use LF only. A CR is an error. |

## Results, errors, and exit codes

Success prints one `OK` line per statement, with the transaction ID, program
line, and new buffer version, plus boundary context:

```text
OK tx#1 line 1: replace pricing.py@v2 2..4 (+3 -2)
1|def total(subtotal, rate):
2|  clamped = max(rate, 0.0)
  ... (1 line)
4|  return round(taxed, 2)
5|def format_usd(amount):
```

If any statement fails, `tx` stages nothing and reports every failing
statement at once, with compiler-style errors that point to the program
lines. Selection errors list the matching file lines, so you can fix the
program without another `tx peek`:

```text
error: `where` text `a` locates 4 lines of f.txt@v1
 --> program:7
  |
7 |     | a
  |       ^ must locate exactly 1 line
note: the lines that contain it
1|alpha
2|bravo
3|charlie
4|delta
help: write text that only one of these lines contains
```

A wrong form fails with the program line and the exact lines to write in
`help`. The exit codes are `0` for staged, `3` for a failed program, and `4`
for a conflict. [Exit codes](commands.md#exit-codes) lists every case.

## What version 0 leaves out

Version 0 skips these until a measured task needs them: `each` over all
matches, `expect any`, regex in `where`, file renames inside a program, and
conditional inserts. To delete or rename a whole file, commit first and use
`git rm` or `git mv`. [Limits](limits.md#delete-or-rename-a-whole-file)
has the steps.

Variables, conditions, loops, multi-line patterns, and anchor snapping are
not planned. The [decision record][adr] explains the design.

[adr]: https://github.com/janbjorge/tx/blob/main/docs/adr/0011-edit-programs-use-a-strict-notation.md