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

If no program arrives on stdin within 5 seconds, `tx exec` exits 3.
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
Separate multiple statements in one program with a single blank line.

### replace

`replace` swaps a target line, span, block, or region with the lines in
`with`.
Use it when you want to rewrite a known block or line range cleanly.

![replace swaps a verified target span with new lines](images/verb-replace.svg)

*`replace` removes the selected span and inserts `with` in its place.
Lines outside the target stay unchanged.*

```text
replace {
  file { pricing.py@v1 }
  target { lines 2..3 }
  first { taxed = subtotal * rate }
  last { return taxed }
  with {
      clamped = max(rate, 0.0)
      taxed = subtotal * clamped
      return round(taxed, 2)
  }
}
```

In `replace`, `tx` aligns the new lines to the indent of the first target
line and adds a note. `insert` follows a narrower rule, given in its
section. `move` and `sub` add no indentation.
In a file indented with tabs, an agent often puts the same spaces before
every new line: a slip into the block margin. `tx` drops those spaces and
says so in a note. In `insert`, it drops them only when a tab follows them
on some line, because text in a string can start with spaces. If a line
still starts with a space after them, that space may stand for a tab, so
`tx` keeps the rules above.
An agent also puts a block value four spaces past `with` instead of two,
so every new line of an `insert` has two spaces too many. In a file
indented with four spaces, where every indent is a multiple of four, a
first line that is two or six spaces deeper than the line above the
place is no nesting step. Comment lines
that start with `*` do not set that indent. `tx` moves
all new lines two spaces left and says so in a note. It leaves the lines
alone after a line that ends with `{`, `(`, `[` or `:` or starts with
`- ` when they are two deeper, in a file with another indent, when a
line has less than two spaces, and when an indent has a tab. These
fixes compose: a slip
can leave the first line without an indent, and then `tx` adds the
indent of the target line, as the insert section below describes.
Inside a multi-line `with` block, every value line starts with the indent
of `with` plus two spaces: four spaces in a statement.
`tx` strips those layout spaces and preserves the remaining spaces
verbatim, so Python or YAML indentation stays exact.
An agent often pastes the new lines of `replace`, `create` or `insert`
without the four spaces, such as Go code with its tabs. When no value
line has the margin, `tx` reads a line that starts with tabs, or at
column 0, as text as written, and says so in a note. `replace` then
aligns the lines to its target. When one value line has the margin, a
line without it keeps the error, because it may count from the file or
from the block. A line of spaces short of the margin is text only when
some line starts with a tab or at column 0. A line with only a tab, a
lone `}`, a header-like line and a tab followed by spaces keep the
error.
In `insert` and `create`, an agent also writes the `}` of a block at the
margin of the value lines, four spaces in a statement, right before the `}` of
the statement. Its value lines then have two spaces too many. `tx` reads
that line as the end of the block when the other value lines have as
many `{` as `}`, no `}` comes first, and each starts with six spaces. It
removes two spaces from each value line and says so in a note. `tx`
refuses a closer at any other indent, and a value that needs the line
to close its braces. A `replace` keeps the error, because a `}` at the
end of its text can close a block of the file.
An `insert` keeps the depth that the writer gave, so `tx` checks it
against the place. The first new line must start with as many tabs as
the line next to the place: the line before the place for `after`,
the line after it for `before`. After a line that ends with `{`, `(`,
`[` or `:`, one more tab is also right. A line next to the place with
spaces in its indent has no tab depth. A first line at column 0 may
mean column 0, as in Markdown or a template string. In every other
case `tx` keeps the error, and the reply names the tab counts.

You can also replace a single line without reading line numbers first by
using `target { line }` and `where`.
To replace a block or section, use `target { block KIND }` or
`target { region }`.

### delete

`delete` removes the selected target and shifts all later lines up.
It takes `file` and a `TARGET`, with no `with` field.

![delete removes the target and shifts later lines up](images/verb-delete.svg)

*`delete` removes the selected indent block. A comment or decorator above
the located line stays in the file.*

```text
delete {
  file { legacy.py }
  target { block indent }
  where { def _old_helper( }
}
```

A `block` always starts at the line that `where` locates.
Decorators, attributes, and comments above that line are outside the
block and remain after `delete`.
To remove those lines too, read the span with `tx peek` and delete
`target { lines N..N }` instead.

For Markdown sections or configuration stanzas, `target { region }`
deletes from the `from` line down to the line right above `until`:

```text
delete {
  file { guide.md }
  target { region }
  from { ## Old setup }
  until { ## Usage }
}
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
insert {
  file { parsers.py }
  place { after line }
  where { import csv }
  with { import json }
}
```

A place can be relative to any target (`before line`, `after line`,
`before block KIND`, `after block KIND`, `before lines N..N`,
`after lines N..N`, `before region`, `after region`).
It can also name a file boundary: `before first line` or `after last line`,
which take no `where` field.
An empty file has both boundary places, and `before first line` orders
before `after last line`.

When the place is `before TARGET` or `after TARGET`, `tx` can fix a
dropped base indent. The reference line is the first line of the target,
also for `after`. If the first new line that is not empty has no indent,
and the reference line has an indent, `tx` adds the indent of the
reference line to every new line that is not empty. Empty lines and the
relative indent stay as they are. `tx` adds a note, as `replace` does.
In every other case, `insert` adds the lines as written. A writer who
gives the first new line an indent is trusted: an insert often sits after
an opener or before a closer, where the new lines have more indent than
the reference line.

### move

`move` cuts a target from one file and inserts it at a `PLACE` in the same
file or another file.
The program never repeats the moved text, which saves tokens and prevents
transcription mistakes.

![move transfers a target block to another place or file](images/verb-move.svg)

*`move` removes the indent block from `pipeline.py` and appends it to
`parsers.py` in one statement.*

```text
move {
  file { pipeline.py }
  target { block indent }
  where { def parse_kv_pairs( }
  to {
    file { parsers.py }
    place { after last line }
  }
}
```

The `to` field is always a block containing `file`, `place`, and any
fields that the place requires, indented one level deeper.
A `move` statement takes exactly one source file in `file`.
Passing multiple source files fails with exit code `3`.

Like `delete`, a `block` target starts at the `where` line.
If the function has decorators or doc comments above it, read the full
span and move `target { lines N..N }` instead.

### sub

`sub` replaces every regular-expression match of `find` with `with` inside
a `SCOPE`, and verifies the exact total substitution count with `expect`.
Use it for renames, updating literals across files, or rewriting lines
inside one block.

![sub replaces regex matches across files and verifies the exact count](images/verb-sub.svg)

*`sub` checks the total substitution count across every listed file. If
the count does not equal `expect`, `tx` rejects the program.*

```text
sub {
  file {
    normalize.py
    routes.py
  }
  target { all lines }
  find { \bnormalize_slug\b }
  with { canonicalize_slug }
  expect { 3 }
}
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

`SCOPE` can be `target { all lines }` or any single-file `TARGET`.
Restricting `sub` to a block changes matches only inside that block:

```text
sub {
  file { client.py }
  target { block indent }
  where { def fetch_user( }
  find { timeout=5 }
  with { timeout=15 }
  expect { 1 }
}
```

`target { line }` with no `where` in `sub` means the one line that `find`
matches. `expect` still counts the substitutions.
`tx` refuses when `find` matches several lines of a file.
`tx` also refuses when `find` takes the indent of the line and `with`
gives none back. Start `with` with the indent, or start `find` after it.
The reply has a note when `tx` took the line from `find`.
A scope of one line, as in `target { lines 7..7 }`, may leave out `first`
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
create {
  file { src/slug.py }
  with {
    def slugify(text):
        return text.lower().replace(" ", "-")
  }
}
```

A `create` statement takes exactly one path, with no version.
The new file ends with a line end.
`tx` does not create an empty file, so `with { }` is an error in
`create`.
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
| `lines N..N` | `first`, `last` | A 1-based inclusive span from a prior read. Write `PATH@vN` in `file`; `tx` needs it only when an edit since the file loaded moved or changed the lines. `first` and `last` verify the boundary lines. A place of one line, as in `place { after lines 7..7 }`, may leave out both. |
| `region` | `from`, `until` | From the single line containing `from` down to the line above the first line below it containing `until`. |

Numbered spans (`lines N..N`) rebase automatically when another edit
inserts or deletes lines above them, and reject overlapping edits with
exit code `2`.
Without a version, `tx` uses the span as written when every version since
the file loaded gives the same lines.
Otherwise `tx` refuses with exit code `2` and asks for the version from
your read.
Text-anchored targets (`line`, `block`, `region`) evaluate against the
current buffer and check for edits by other actors since the version in
`file`, or else since your last read.
For a `block` or `region` of `replace`, `delete` or `move`, a deletion
by another actor right below the lines also conflicts: it may have cut
the last lines of the block.
A version on `insert`, `sub`, or the destination of a `move` asks for the
same check on the lines that the statement locates.

## Several files in one statement

`replace`, `delete`, `insert`, and `sub` accept multiple paths in `file`,
one path per line in a block:

```text
sub {
  file {
    src/a.rs
    src/b.rs
  }
  target { all lines }
  find { old_name }
  with { new_name }
  expect { 2 }
}
```

Each listed file must satisfy the locate fields once, or the program fails
with exit code `2` and names the offending file.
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

Each field uses `NAME { value }` on one line, or a multi-line block.
Fields keep the exact order shown below.

```text
replace {
  file { PATH }
  TARGET
  with { TEXT }
}

delete {
  file { PATH }
  TARGET
}

insert {
  file { PATH }
  PLACE
  with { TEXT }
}

move {
  file { PATH }
  TARGET
  to {
    file { PATH }
    PLACE
  }
}

sub {
  file { PATH }
  SCOPE
  find { PATTERN }
  with { TEXT }
  expect { N }
}

create {
  file { PATH }
  with { TEXT }
}

TARGET is one of:
  target { line }        the one line that contains TEXT
  where { TEXT }

  target { block KIND }  the block that starts at the one line that
  where { TEXT }         contains TEXT

  target { lines N..N }  a span from a read; write the file as PATH@vN
  first { TEXT }         TEXT is in the first line of the span
  last { TEXT }          TEXT is in the last line of the span
                         an empty TEXT, as in `last { }`: the line has no text

  target { region }      the lines from the one line that contains FROM
  from { FROM }          down to the first line below it that contains
  until { UNTIL }        UNTIL; that line is not part of the region

PLACE is one of:
  place { before line }        before or after a TARGET: the words of its
  where { TEXT }               target field go in the place, and its other
                               fields go on the lines below
  place { after lines N..N }   a place of one line, as in `after lines 7..7`,
  first { TEXT }               may leave out first and last
  last { TEXT }

  place { before first line }
  place { after last line }

SCOPE is one of:
  target { all lines }   the file field can then name several paths
  target { line }        with no where: the one line that find matches
  target { lines 7..7 }  a span of one line may leave out first and last
  TARGET

KIND   indent, brace, bracket, paren, para
PATH   src/a.py, or src/a.py@v3 when the target is lines N..N
N      1, 147: a whole number above 0 with no leading zero
TEXT   raw characters: no quotes and no escapes
```

## The rules

The notation has one canonical spelling for each meaning, and `tx` infers
nothing.
The parser accepts a program only when its canonical print equals the
input byte for byte, with these exceptions. Spaces on an empty line do not
count, and `tx` drops an indent that every line of the program shares. It
also drops an indent that the lines of one statement after its header
share, as in fields on four spaces. This holds when each block value stays
two spaces past its field, or when the value is the `with` of a
`replace`, which `tx` aligns to its target; else the layout error stands,
since the spaces may be text. A field on one line, as in `where { x }`,
may have any indent, since it holds no text before its name.

| Of | Rule |
| --- | --- |
| Layout | `VERB {`, then each field with two leading spaces, then `}`. No trailing spaces. `tx` reads a line of spaces as an empty line, so a blank line of a block can have the indent of the lines around it. |
| Program | One or more statements with one blank line between them. End with a newline. |
| One-line form | Required for a value of one line, braces included, except when the value needs a block. `tx` reads the text between `NAME { ` and the last ` }` of the line. It does not count the braces in the text. An empty value is `NAME { }`, with one space between the braces. |
| Block form | Required for a multi-line value, and for a value of one line that starts with a field name and `{`, or ends with a space or a tab. Indent each value line to the indent of `NAME` plus two spaces. A block that holds a value that the one-line form can take is an error, except in the `with` of `replace`, `insert`, and `create`. |
| Braces in text | A `{` or `}` in a value is literal text, in the one-line form and in a block. Only a `}` at the indent of `NAME` closes a block. |
| Empty value | `NAME { }` is the one spelling. `with { }` is one empty line, and in `sub` it is an empty replacement. An empty `first` or `last` stands for a line with no text. An empty `where`, `from`, `until`, or `find` is an error. |
| Order and count | Fields appear at most once and follow the synopsis order (`first` before `last`, `from` before `until`). |
| Words | Lowercase keywords, no comments. Pass `--intent "..."` for the reason. |
| Paths | Relative to the workspace root; a path can hold spaces. Put multiple paths on separate lines in a `file` block. |
| `@vN` | Optional with `lines N..N`. Without it, `tx` refuses the span when an edit since the file loaded moved or changed those lines. With every other target, `tx` checks the located lines for edits by other actors since that version. A `create` takes no version. |
| `lines N..N` | Start cannot exceed end. One line is `lines 5..5`. |
| Single-line fields | `where`, `first`, `last`, `from`, `until`, `find`, and `sub`'s `with` must be one line. |

A value of one line stays on one line. `tx` keeps its braces verbatim, and
the braces do not need to pair:

```text
replace {
  file { app.js }
  target { line }
  where { if (ready) { }
  with { if (ready && armed) { }
}
```

`tx` does not check the braces of a value. If a field lacks its closing
` }` and its text ends with ` }`, `tx` reads a shorter text and reports
no error.

A value that starts with a field name and `{`, or ends with a space or a
tab, goes in a block. A slip looks the same as such a value, so `tx`
refuses the one-line form. The error shows both readings, each with a fix
that `tx` accepts.

An agent often slips in the braces of a one-line text field: `where`,
`first`, `last`, `from`, `until`, `find`, or `with`. `tx` reads a slip that
has one reading, and the reply has a note that names the line:

- The line has no closing ` }`. The next line is a field with the same
  indent, or a `}` with a smaller indent. `tx` takes the rest of the line
  as the value. A `}` with the same indent on the next line closes the
  field, and `tx` drops that line.
- The closing `}` has no space before it. `tx` adds the space. It refuses
  when the text ends with `{`, `}`, or `\`, or has more `{` than `}`,
  because the `}` can be text.
- The value ends with `{` and one space, as in `where { if ready {  }`.
  `tx` drops the space.

`tx` refuses every other slip. Examples are a value that ends with
another space, and a value that goes on in the next line. Text that ends
with a space goes in a block.

An empty `first` or `last` checks that the line has no text: the line is
empty, or it holds only white space. Use it for a span that starts or
ends at a blank line:

```text
delete {
  file { notes.txt }
  target { lines 4..6 }
  first { old note }
  last { }
}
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
diagnostics pointing to the exact program lines to fix.
Selection and count errors include the matching file lines so you can
correct the program without another `tx peek`:

```text
error: `where { a }` locates 4 lines of f.txt@v1
 --> program:4
  |
4 |   where { a }
  |           ^ must locate exactly 1 line
note: the lines that contain it
1|alpha
2|bravo
3|charlie
4|delta
help: write text that only one of these lines contains
```

If several lines contain the `where` text, `tx` takes the line whose whole
text it is, apart from spaces at its edges, when exactly one line has
that text. The reply then has a `note:` that names the line. With two
such lines, or none, `tx` shows the error above. The `from` field of a
region follows the same rule.

An agent often gives a field the wrong shape. `tx` reads four of these
shapes when each has one reading, and the reply has a note that names
the line:

- An `insert` with a `target` and a `place` for the same position, as
  in `target { line }` and `place { after line }`. `tx` drops the
  `target` and keeps the locators below the `place`. It refuses a
  `target` that differs from the `place`, as in `place { after last line }`.
- A `target` that holds a `where`, as in `target { where { TEXT } }`.
  `tx` reads `target { line }` and `where { TEXT }`.
- A `where` with no `target` in `replace`, `delete`, `move` or `sub`.
  `tx` reads `target { line }`.
- Several `file` fields at the start of a statement. `tx` reads them
  as one `file` field with all the paths. That field must be valid:
  a `create` or a `move` has one file, and a path named twice is an
  error.

If a program has only a layout mistake, such as a space before the `}`
that closes the statement, the error returns the canonical program ready
to resubmit:

```text
error: the layout is not canonical
 --> program:6
  |
6 |  }
  | ^^ write `}`
help: tx read your program as the program below; send it
replace {
  file { f.txt }
  target { line }
  where { bravo }
  with { x }
}
```

| Code | Meaning |
| --- | --- |
| `0` | `tx` staged the program. |
| `2` | A selection or check failed: ambiguous `where`, `expect` or anchor mismatch, overlapping statements, a conflict, or a `create` path that has a file. |
| `3` | The program failed to parse, a regex is invalid, or a file is missing. |
| `4` | A staged file changed externally on disk, or a file appeared at the path of a staged `create`. |

If multiple statements fail, the exit code matches the first error.

## What version 0 leaves out

Version 0 includes only proven needs.
These features wait for a measured task that justifies them: `each` over
all matching lines, `expect any`, regex in `where`, literal `find`, a file
rename inside a program, including leading comments in a block, scoped
targets for verbs other than `sub`, and conditional inserts.

Variables, conditions, loops, multi-line patterns, and anchor snapping are
not planned.
The [decision record][adr] explains the design rationale.

[adr]: https://github.com/janbjorge/tx/blob/main/docs/adr/0011-edit-programs-use-a-strict-notation.md