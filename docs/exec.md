# Edit programs

`tx exec` is the single edit interface in `tx`.
It reads a short program of statements from stdin and stages every
statement as one atomic transaction in `.tx/state.db`, or it stages nothing.
Source files on disk stay unchanged until `tx commit` writes them, and
one `tx undo` reverts the entire program.
After an undo, the line numbers of a read from before the program are
valid again.

Six verbs cover every edit: `replace`, `delete`, `insert`, `move`, `sub`,
and `create`.
A line of text can locate most targets directly, so you often skip a
separate read turn.

## Run a program

Send the program on stdin and quote the heredoc delimiter (`<<'TX'`) so
the shell does not expand `$` or backslashes.

If no program arrives on stdin within 5 seconds, `tx exec` exits 2.
This stops a script that forgot the heredoc from hanging.
Set `TX_EXEC_STDIN_TIMEOUT` to the number of seconds to wait.
A value of `0` waits forever.

```text
tx exec [--intent <INTENT>] [--root <ROOT>] [--agent <AGENT>] [--diff] < program
```

`--intent` records why the change is necessary in `tx log` and `tx watch`.
`--diff` prints the full unified diff instead of the compact boundary view.
`tx exec --help` prints the full notation, every verb, and an example.

## The six verbs

Every statement starts with a verb, names one or more files, selects a
target or place, and gives any new text.
Write the statements one after the other and end the program with an `end`
line.

### replace

`replace` swaps a target line, span, block, or region with the lines in
`with`.
Use it to rewrite a known block or line range.

![replace swaps a verified target span with new lines](images/verb-replace.svg)

*`replace` removes the selected span and inserts `with` in its place.
Lines outside the target stay unchanged.*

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

`tx` writes `with` exactly as written, in every verb. It does not align,
dedent, or reindent the text. Write each new line with the indent that it
has in the file.

You can also replace a single line without reading line numbers first by
using the `line` target with `where`.
To replace a block or section, use the `block KIND` or `region` target.

### delete

`delete` removes the selected target and shifts all later lines up.
It takes `file` and a `TARGET`, with no `with` field.

![delete removes the target and shifts later lines up](images/verb-delete.svg)

*`delete` removes the selected indent block. A comment or decorator above
the located line stays in the file.*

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

A `block` always starts at the line that `where` locates.
Decorators, attributes, and comments above that line are outside the
block and remain after `delete`.
To remove those lines too, read the span with `tx peek` and delete
the `lines N..N` target instead.

For Markdown sections or configuration stanzas, the `region` target
deletes from the `from` line down to the line right above `until`:

```text
delete
  file
    | guide.md
  target
    | region
  from
    | ## Old setup
  until
    | ## Usage
end
```

The `until` line itself stays in the file.

### insert

`insert` adds the lines in `with` at a `PLACE` without deleting or
modifying any existing line.
Use it to add imports, append new functions, or populate an empty file.

![insert adds new lines at a place without deleting existing lines](images/verb-insert.svg)

*`insert` places `import json` directly below the anchored line and shifts
later lines down.*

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

A place can be relative to any target (`before line`, `after line`,
`before block KIND`, `after block KIND`, `before lines N..N`,
`after lines N..N`, `before region`, `after region`).
It can also name a file boundary: `before first line` or `after last line`,
which take no `where` field.
An empty file has both boundary places, and `before first line` orders
before `after last line`.

`insert` adds the lines as written. It adds no indent to them.

### move

`move` cuts a target from one file and inserts it at a `PLACE` in the same
file or another file.
The program does not repeat the moved text.
This saves tokens and prevents transcription mistakes.

![move transfers a target block to another place or file](images/verb-move.svg)

*`move` removes the indent block from `pipeline.py` and appends it to
`parsers.py` in one statement.*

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

In `move`, the fields before `to` describe the source. `to` holds the
destination file, and the PLACE after it describes the destination place.
`to` is required, also for a move inside one file.
A `move` statement takes exactly one source file in `file`.
Passing multiple source files fails with exit code `3`.

Like `delete`, a `block` target starts at the `where` line.
If the function has decorators or doc comments above it, read the full
span and move the `lines N..N` target instead.

### sub

`sub` replaces every regular-expression match of `find` with `with` inside
a `SCOPE`, and verifies the exact total substitution count with `expect`.
Use it for renames, updating literals across files, or rewriting lines
inside one block.

![sub replaces regex matches across files and verifies the exact count](images/verb-sub.svg)

*`sub` checks the total substitution count across every listed file. If
the count does not equal `expect`, `tx` rejects the program.*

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

`find` is a regular expression, matching line by line as `tx find` does.
Escape literal regex metacharacters (`. ( ) [ ] { } * + ? ^ $ | \`) with
a backslash.
If a pattern matches nothing while its characters appear as literal text,
the error prints the escaped pattern for you.

`with` in `sub` is always one line.
Use `$1` or `${name}` for capture groups and `$$` for a literal dollar
sign.
Write `${1}_x` to end a group number before text. A name takes all the
letters, digits, and underscores after the `$`.
A group that the pattern does not define is an error, with these
exceptions. Each one has a note in the reply:
- `$1text`, with group 1 in the pattern, means `${1}text`.
- `$name` or `${name}`, with no group at all in the pattern, is text.
  It is a shell or PHP variable, not a group.
- `${...}` with a name that has other characters, such as `${(k)map}`,
  is text.
A pattern with groups and a `$name` that it lacks is still an error:
the name can be a typo.

`SCOPE` can be the `all lines` target or any single-file `TARGET`.
Restricting `sub` to a block changes matches only inside that block:

```text
sub
  file
    | client.py
  target
    | block indent
  where
    | def fetch_user(
  find
    | timeout=5
  with
    | timeout=15
  expect
    | 1
end
```

The `line` target with no `where` in `sub` means the one line that `find`
matches. `expect` still counts the substitutions.
`tx` refuses when `find` matches several lines of a file.
`tx` also refuses when `find` takes the indent of the line and `with`
gives none back. Start `with` with the indent, or start `find` after it.
The reply has a note when `tx` took the line from `find`.
A scope of one line, as in the `lines 7..7` target, may leave out `first`
and `last`. The version names the line, and `find` and `expect` check it.

`expect` is required and counts substitutions across all files in the
statement together.
`sub` is textual and does not resolve language symbols, so it will also
match text inside comments or strings unless your pattern excludes them.

### create

`create` makes a new file with the lines in `with`.
No file can have the path yet, on disk or in a staged `create`.
`tx` makes the folders of the path when `tx commit` writes the file.

```text
create
  file
    | src/slug.py
  with
    | def slugify(text):
    |     return text.lower().replace(" ", "-")
end
```

A `create` statement takes exactly one path, with no version.
The new file ends with a line end.
A `with` in `create` has the lines of the new file.
Until the commit, the new file is a staged buffer: `tx peek` and later
programs see it, but `tx find` does not search it.
Another statement of the same program cannot edit the new file, so put
all of its lines in the `create`.

## Targets and places

Four target forms select lines in `replace`, `delete`, `move`, and scoped
`sub`:

| Target | Fields | How it selects lines |
| --- | --- | --- |
| `line` | `where` | The single line containing the literal, case-sensitive text. Zero or multiple matches fail. |
| `block KIND` | `where` | The structural block starting at the single `where` line. `KIND` is `indent`, `brace`, `bracket`, `paren`, or `para`. |
| `lines N..N` | `first`, `last` | A 1-based inclusive span from a prior read. Write `PATH@vN` in `file`; `tx` needs it only when an edit since the file loaded moved or changed the lines. `first` and `last` verify the boundary lines. A place of one line, as in `after lines 7..7`, may leave out both. |
| `region` | `from`, `until` | From the single line containing `from` down to the line above the first line below it containing `until`. |

Numbered spans (`lines N..N`) rebase automatically when another edit
inserts or deletes lines above them, and reject overlapping edits with
exit code `4`.
Without a version, `tx` uses the span as written when every version since
the file loaded gives the same lines.
Otherwise `tx` refuses with exit code `3` and asks for the version from
your read.
Text-anchored targets (`line`, `block`, `region`) evaluate against the
current buffer.
They check for edits by other actors since the version in `file`, or
else since your last read.
For a `block` or `region` of `replace`, `delete` or `move`, a deletion
by another actor right below the lines also conflicts: it may have cut
the last lines of the block.
A version on `insert`, `sub`, or the destination of a `move` asks for the
same check on the lines that the statement locates.

## Several files in one statement

`replace`, `delete`, `insert`, and `sub` accept multiple paths in `file`,
one path on each text line:

```text
sub
  file
    | src/a.rs
    | src/b.rs
  target
    | all lines
  find
    | old_name
  with
    | new_name
  expect
    | 2
end
```

Each listed file must satisfy the locate fields once, or the program fails
with exit code `3` and names the offending file.
In `sub`, `expect` sums substitutions across all listed files together.
To make several independent edits in one file, write separate statements.

## Plan for one request

Each CLI invocation from an agent costs a model round trip.
Read all targets you need first, then send one program that performs the
entire task.

Every statement in a program sees the files as they existed before the
program started.
One statement therefore never shifts the line numbers of another statement
in the same program, and statement order has no effect.
Two statements that modify the same line, or two inserts at the same
place, reject the program.

If a program fails, the reply reports every failing statement together so
one follow-up request can fix all of them.
Split work across multiple programs only when a later edit depends on text
you must inspect first.

## The synopsis

A program is one or more statements and an `end` line.
A statement is a verb line and its fields.
A field is its name alone on a line, then one or more text lines.
A text line is `| ` (a pipe and one space) and then the text.
Fields keep the exact order shown below.

```text
replace
  file
    | PATH
  TARGET
  with
    | TEXT

delete
  file
    | PATH
  TARGET

insert
  file
    | PATH
  PLACE
  with
    | TEXT

move
  file
    | PATH
  TARGET
  to
    | PATH
  PLACE

sub
  file
    | PATH
  SCOPE
  find
    | PATTERN
  with
    | TEXT
  expect
    | N

create
  file
    | PATH
  with
    | TEXT
end

TARGET is one of:
  target                    the one line that contains TEXT
    | line
  where
    | TEXT

  target                    the block that starts at the one line that
    | block KIND            contains TEXT; KIND is indent, brace, bracket,
  where                     paren, or para
    | TEXT

  target                    a span from a read; write the file as PATH@vN
    | lines N..N            TEXT in first is in the first line of the span
  first                     TEXT in last is in the last line of the span
    | TEXT                  an empty line, as in a lone `|`: the line has
  last                      no text
    | TEXT

  target                    the lines from the one line that contains FROM
    | region                down to the first line below it that contains
  from                      UNTIL; that line is not part of the region
    | FROM
  until
    | UNTIL

PLACE is one of:
  place                     before or after a TARGET: the words of its
    | before line           target field go in the place, and its other
  where                     fields follow it
    | TEXT

  place                     a place of one line, as in `after lines 7..7`,
    | after lines N..N      may leave out first and last
  first
    | TEXT
  last
    | TEXT

  place
    | before first line
  place
    | after last line

In a move, the PLACE follows the `to` field.

SCOPE is one of:
  target                    the file field can then name several paths
    | all lines
  target                    with no where: the one line that find matches
    | line
  target                    a span of one line may leave out first and last
    | lines 7..7
  TARGET

KIND   indent, brace, bracket, paren, para
PATH   src/a.py, or src/a.py@v3 when the target is lines N..N
N      1, 147: a whole number above 0 with no leading zero
TEXT   raw characters: no quotes and no escapes
```

## The rules

The notation has one spelling for each meaning, and `tx` infers nothing.
`tx` does not repair a program. A program in a wrong form is an error,
and the error says what to write.

| Of | Rule |
| --- | --- |
| Line kinds | `tx` reads a program line by line. A line is a verb line, a field line, a text line, the `end` line, or a blank line. Any other line is an error. Spaces and tabs before a line do not count. Trailing spaces and tabs after a verb, a field name, or `end` do not count. |
| Program | One or more statements, then `end` alone on its line. A program with no `end` line fails, because it may be cut off, and nothing is staged. Only blank lines may follow `end`. |
| Verb and field lines | A verb or a field name stands alone on its line. Text after it is an error. |
| Text lines | A text line starts with `| `: a pipe and one space. The text is everything after those two characters, exact: spaces, tabs, braces, quotes, `$`, `\`, and `|` are all text. `|` alone is an empty line. `|` followed by any other character is an error. `|  ` (a pipe and two spaces) is a line of one space. |
| Blank lines | Between statements, between fields, and around `end`, blank lines do not count. A blank line between two text lines of one field is an error: write `|` for an empty line. |
| Empty value | `|` alone is an empty line. `with` then `|` is one empty line, and in `sub` it is an empty replacement. An empty `first` or `last` stands for a line with no text. An empty `where`, `from`, `until`, or `find` is an error. |
| Order and count | Fields follow the synopsis order (`first` before `last`, `from` before `until`) and appear at most once. In `move`, the fields before `to` describe the source and the fields after it describe the destination, so `where` can appear on both sides. |
| Number of lines | `with` has one or more lines in `replace`, `insert`, and `create`, and exactly one line in `sub`. `file` has one or more paths in `replace`, `delete`, `insert`, and `sub`, and exactly one path in `move` and `create`. Every other field has exactly one line. |
| Words | Verbs, field names, the words of a target or place, and `@v` are lowercase only. Any other case is an error. No comments. Pass `--intent "..."` for the reason. |
| Paths | Relative to the workspace root; a path can hold spaces. Put multiple paths on separate text lines of `file`. |
| `@vN` | Optional with `lines N..N`. Without it, `tx` refuses the span when an edit since the file loaded moved or changed those lines. With every other target, `tx` checks the located lines for edits by other actors since that version. A `create` takes no version. |
| `lines N..N` | Start cannot exceed end. One line is `lines 5..5`. |
| Line ends | LF only. CR is an error. One leading UTF-8 BOM is stripped. The `end` line needs its LF. |

Text is exact, so a brace in a value needs no care and no pairing:

```text
replace
  file
    | app.js
  target
    | line
  where
    | if (ready) {
  with
    | if (ready && armed) {
end
```

`tx` keeps each text line with its trailing spaces.

An empty `first` or `last` checks that the line has no text: the line is
empty, or it holds only white space. Use it for a span that starts or
ends at a blank line:

```text
delete
  file
    | notes.txt
  target
    | lines 4..6
  first
    | old note
  last
    |
end
```

## Results, errors, and exit codes

A successful program prints one `OK` line per statement with the
transaction ID, program line, and new buffer version, plus boundary
context lines.

```text
OK tx#1 line 1: replace pricing.py@v2 2..4 (+3 -2)
1|def total(subtotal, rate):
2|  clamped = max(rate, 0.0)
  ... (1 line)
4|  return round(taxed, 2)
5|def format_usd(amount):
```

If any statement fails, `tx` stages nothing and prints compiler-style
diagnostics. They point to the exact program lines to fix.
Selection and count errors include the matching file lines so you can
correct the program without another `tx peek`:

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

Several lines can contain the `where` text. Then `tx` takes the one line
whose whole text, apart from spaces at its edges, is that text. The reply
then has a `note:` that names the line. With two such lines, or none,
`tx` shows the error above. The `from` field of a region follows the
same rule.

A program with a wrong form fails. The error names the program line and
gives the exact lines to write in `help`. Each of these is an error:

- A line with text after a verb or a field name, such as `where fn timeout(`.
- A text line with no space after the `|`.
- A blank line between two text lines of one field.
- A field with no text line, or with more lines than it takes.
- A line of the old brace form, such as `replace {` or `}`.
- A program with no `end` line.

For example, a field name with text after it:

```text
error: a field name stands alone on its line
 --> program:6
  |
6 |   where fn timeout(
  |         ^^^^^^^^^^^
help: write 'where' and then '| fn timeout('
```

| Code | Meaning |
| --- | --- |
| `0` | `tx` staged the program. |
| `3` | The program failed: it did not parse, a selection or check failed (ambiguous `where`, `expect` or anchor mismatch, overlapping statements, a `create` path that has a file), a regex is invalid, or a file is missing. |
| `4` | A `CONFLICT` with an edit since your read, a staged file changed externally on disk, or a file appeared at the path of a staged `create`. |

If multiple statements fail, the exit code matches the first error.

## What version 0 leaves out

Version 0 leaves out these features until a measured task needs them:
`each` over all matching lines, `expect any`, regex in `where`, literal
`find`, a file rename inside a program, including leading comments in a
block, scoped targets for verbs other than `sub`, and conditional
inserts.
To delete or rename a whole file, commit first and then use `git rm` or
`git mv`. [Limits](limits.md#delete-or-rename-a-whole-file) has the
steps.

Variables, conditions, loops, multi-line patterns, and anchor snapping are
not planned.
The [decision record][adr] explains the design rationale.

[adr]: https://github.com/janbjorge/tx/blob/main/docs/adr/0011-edit-programs-use-a-strict-notation.md