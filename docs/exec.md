# Edit programs

Some changes need several edits that must all succeed, or none.
A rename across three files is one example.
Moving a function and correcting an import is another.
A program lets you write all these edits in one request.
`tx exec` stages the full program as one transaction, or it stages nothing.

A program also helps when a line of text can locate the target.
You write the text of the line, and `tx` finds the line.
The agent needs no read turn to learn line numbers first.
A program with one statement makes one edit.

A program does not write to disk.
The staged result stays in the daemon until `tx commit` writes it.
One `tx undo` reverts the whole program.

## Run a program

`tx exec` reads the program from stdin.
Quote the heredoc delimiter, so the shell does not change `$` or
backslashes in the text.

```text
tx exec [--intent <INTENT>] [--root <ROOT>] [--agent <AGENT>] [--diff] < program
```

The `--intent` flag records why the change is necessary.
The `--diff` flag adds the full diff after the report lines.
`tx exec --help` prints the notation: each verb, each part, and one example.

A program that moves a function and corrects an import, without a read:

```text
tx exec <<'TX'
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

## Plan for one request

Each request from an agent costs one model round trip.
A change with ten edits can take ten requests, or one planned program.

Find and read every target first, in one shell call if possible.
Then write all edits as statements of one program.
Each statement sees the files as they are before the program.
Thus a statement does not move the line numbers of another statement.
All numbered spans can come from the same read.
A `where` field or a `sub` statement needs no read at all.

If the program fails, the reply lists each failing statement.
One more request corrects all of them.
Split a change into several programs only when an edit depends on
output that you must read first.

## The synopsis

A program is a list of statements, one for each change.
Each statement selects lines and gives a payload.
Each field is `NAME { value }` or a block (see "The rules").
Each statement has the layout of one of the forms below.
The words in capitals stand for the parts that follow the forms.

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

TARGET is one of:
  target { line }        the one line that contains TEXT
  where { TEXT }

  target { block KIND }  the block that starts at the one line that
  where { TEXT }         contains TEXT

  target { lines N..N }  a span from a read; write the file as PATH@vN
  first { TEXT }         TEXT is in the first line of the span
  last { TEXT }          TEXT is in the last line of the span

  target { region }      the lines from the one line that contains FROM
  from { FROM }          down to the first line below it that contains
  until { UNTIL }        UNTIL; that line is not part of the region

PLACE is one of:
  place { before TARGET }    TARGET: the head of a TARGET above, as in
  place { after TARGET }     place { before line }, then its fields
  place { before first line }
  place { after last line }

SCOPE is one of:
  target { all lines }   the file field can then name several paths
  TARGET

KIND   indent, brace, bracket, paren, para
PATH   src/a.py, or src/a.py@v3 when the target is lines N..N
N      1, 147: a whole number above 0 with no leading zero
TEXT   raw characters: no quotes and no escapes
```

The fields have these rules:

- `file` has one or more paths, one on each line of a block.
- `where`, `first`, `last`, `from`, `until`, and `find` have one line.
- `with` has the new lines. In `sub` it has exactly one line.
- `find` is a regular expression, as `tx find` reads it.
- `expect` is only in `sub`, as its last field.
- `to` is only in `move`, and only as a block. Its fields are `file`,
  `place`, and the fields of the place.
- `all lines` is only in `sub`.

The fields of a statement have a fixed order: the order of the forms
above. Of the fields of a target, `first` comes before `last`, and
`from` comes before `until`.

## The rules

The notation has one spelling for each meaning, and `tx` infers nothing.
The parser accepts a program only if the canonical print of the result
equals the input byte for byte.
Anything that the synopsis does not show is an error.
The table lists the rules that the synopsis cannot show.

| Of | Rule |
| --- | --- |
| Layout | Verb, one space, `{`. Then each field with two spaces first. Then `}`. No space at a line end. |
| A program | One or more statements, with one empty line between them. No other empty line outside a block value. A line end closes the program. |
| Fields | A field is `NAME { value }` on one line, or a block. A block has `NAME {`, the value lines, and `}` at the indent of `NAME`. |
| One-line form | The value is the text between `NAME { ` and the last ` }`. This form is required when the value is one line, is not empty, and holds no `{` or `}`. |
| Block form | Required for each other value: several lines, an empty value, or a brace. Each value line has two spaces more than `NAME`. `tx` removes these two spaces and keeps the rest as it is. An empty line inside a block is an empty value line. A block with no line is an error. |
| Braces | A brace in a value is an ordinary character in a block. `with { with { x } }` is an error: the value holds braces, so it goes in a block. A statement cannot contain a statement. |
| Once | Each field is in a statement at most one time. |
| Order | The fields of a statement have the order of the synopsis. |
| Words | Lowercase. No comments. `tx exec --intent "..."` gives the reason. |
| Old forms | `NAME\|text`, a bare `file PATH`, a bare target or place line, and a bare `expect N` are errors. The error gives the new spelling. |
| Paths | Relative to the workspace root, with no space. Several paths go one on each line in a `file` block. A path with a space, as in `file { a.rs b.rs }`, is an error. |
| `@vN` | Necessary with `lines N..N`. An error with each other target. |
| `lines N..N` | The first number is not above the second. One line is `lines 5..5`. |
| `where`, `first`, `last`, `from`, `until`, `find` | The value is exactly 1 line. |
| `where` | Locates exactly one line. Zero or several is an error. |
| `from`, `until` | `from` locates exactly one line. `until` takes the first line below it that contains the text. No such line is an error. |
| `to` | Only in `move`, and only as a block. Its lines are fields: `file`, `place`, and the fields of the place. They follow the same rules, one level deeper. |
| Empty text | An empty line is a block with one empty value line, in `with`. |
| Shell | Quote the heredoc delimiter: `<<'TX'`. Without the quotes, the shell changes `$` and backslashes in the text. |
| `with` in `sub` | Exactly one line. `$1` and `${name}` are groups and `$$` is one dollar sign. A group that the pattern does not define is an error. Write `${1}_x`, not `$1_x`. |
| `expect` | Only in `sub`, as its last field. |

## Several files in one statement

Each verb takes one or more paths in `file`.
The statement then runs once for each file.
Put one path on each line in a block.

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

- Each file must match the locate fields exactly one time, as for one
  file. If one file does not, the program fails with exit code `2`, and
  the error names that file.
- In `sub`, `expect` counts the substitutions in all files of the
  statement together.
- `move` takes exactly one source file. Several files are an error, with
  exit code `3`.
- Several edits in one file are several statements. There is no group
  syntax.

## What a program means

Each statement sees the files as they are before the program.
This is also true for each file of a statement.
The order of statements has no meaning.
Two statements that change the same line reject the program.
Two inserts at the same place also reject it.
An empty file has two places: `before first line` and `after last line`.
The first one goes before the second one.
`tx` stages all statements, or it stages nothing.

| Of | Meaning |
| --- | --- |
| `where` | Locates the one line that contains the literal text. |
| `first`, `last` | The first and the last line of the span contain the literal text. |
| `block kind` | The block that starts at the located line. No language parser. |
| `lines N..N` | A span from a read. `tx` moves it across unrelated changes. An overlapping change rejects the program. |
| `region` | From the line that `from` locates down to the line above the `until` line. The `until` line is not part of the region. |
| `line`, `block`, `region` | They use the content at staging. The located lines protect them. |
| `before first line`, `after last line` | The start and the end of the file. No `where`. |
| `replace` | Puts the `with` lines in the place of the target. `tx` adds no indentation. |
| `delete` | Removes the target. |
| `insert` | Adds the `with` lines at the place. |
| `move` | Takes the target to the place, also in a different file. The program does not repeat the text. |
| `sub` | Replaces each match of the pattern in the scope. It works inside lines and is textual. It does not resolve symbols. |
| `expect` | The exact number of substitutions in all files of the statement. A different number rejects the program. |

If the text that you wrote is not on the line, the program fails.

## More examples

A numbered `replace` after a read.
The `@v1` comes from the read, and the two anchors check the span.

```text
replace {
  file { pricing.py@v1 }
  target { lines 147..149 }
  first { taxed = }
  last { return discounted }
  with {
        clamped_discount = min(max(discount_pct, 0.0), 100.0)
        discounted = subtotal * (1.0 - clamped_discount / 100.0)
        total = discounted * (1.0 + tax_rate)
        return round(total, 2)
  }
}
```

The value lines of a block have two spaces more than the field name.
`tx` removes these two spaces only.
The four spaces of the Python indent stay in the text.

Delete a function that a line locates, and add an import after a line.

```text
delete {
  file { legacy.py }
  target { block indent }
  where { def _old_helper( }
}

insert {
  file { parsers.py }
  place { after line }
  where { import csv }
  with { import json }
}
```

Delete a Markdown section up to the next heading.
`until` takes the first line below the `from` line, and that line stays.

```text
delete {
  file { guide.md }
  target { region }
  from { ## Old setup }
  until { ## Usage }
}
```

Rename a name in three files, and change one value inside one function.
The `expect` field states how many substitutions you expect.

```text
sub {
  file {
    normalize.py
    catalog.py
    routes.py
  }
  target { all lines }
  find { \bnormalize_slug\b }
  with { canonicalize_slug }
  expect { 7 }
}

sub {
  file { client.py }
  target { block indent }
  where { def fetch_user( }
  find { timeout=5 }
  with { timeout=15 }
  expect { 1 }
}
```

A text with a brace goes in a block, and the text stays as it is.
This block replaces a line with the text `with { x }`.

```text
replace {
  file { notes.txt }
  target { line }
  where { old note }
  with {
    with { x }
  }
}
```

## How a result reads

A success prints one line for each statement, with the new version of each
file.
The line starts with `OK`, the transaction number, and the program line.
For `sub`, the line gives the number of substitutions.
This report comes from a program that moves one line from `a.txt` to
`b.txt` and then runs a `sub` on `b.txt`.

```text
OK tx#1 line 1: move 1 lines a.txt@v2 -> b.txt@v4 3..3
2|y2
3|two
OK tx#1 line 9: sub 2 substitutions in b.txt@v4
```

A `replace` reports its new lines and one line of context on each side.

```text
OK tx#1 line 1: replace f.txt@v2 3..3 (+1 -1)
2|bravo
3|one\two
4|delta
```

## How an error reads

One problem rejects the full program, and `tx` stages nothing.
The reply lets you correct the program in one more request.
You do not need a second read of the file.

An error has the shape of a Rust compiler diagnostic.

```text
error: a block has no line number
 --> program:3
  |
3 |   target { block indent:2 }
  |                        ^^
help: write
  target { block indent }
  where { TEXT }

error: program rejected with 1 error; nothing staged
```

| Part | Meaning |
| --- | --- |
| `error:` | What is wrong. |
| `-->` | The line of the program that you must change. |
| `^` | The part of that line that is wrong, with a short label. |
| `note:` | A fact for the repair, such as lines of the file. |
| `help:` | What to do. The lines below it are program text. |

Copy the lines below `help:` into the program exactly as they are.
The two spaces before a field are part of the text.
A word in capitals, such as `TEXT`, is a value that you supply.
The reply has one error for each statement that fails.
The last line gives the number of errors.

A selection error shows the lines of the file that the repair needs.
The version lets you use `lines N..N` if no text is unique.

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

A count error shows the lines that have a match, and the line to write.

```text
error: the pattern has 5 matches, not 1
 --> program:6
  |
6 |   expect { 1 }
  |            ^ found 5 in f.txt
note: the lines with a match
f.txt@v1
1|alpha
2|bravo
3|charlie
4|delta
help: write this if all 5 are intended, or narrow the scope or the pattern
  expect { 5 }
```

A pattern can match nothing while its characters occur as literal text.
The reply then gives the escaped pattern.

```text
error: the pattern has no match in h.txt
 --> program:4
  |
4 |   find { foo(bar) }
  |          ^^^^^^^^ matches nothing as a regular expression
note: the same characters occur 2 times as literal text
help: for literal text write these two fields
  find { foo\(bar\) }
  expect { 2 }
```

A value with a brace in the one-line form is an error.
The help gives the block form.

```text
error: a value with braces goes in a block
 --> program:4
  |
4 |   with { with { x } }
  |          ^^^^^^^^^^
help: write
  with {
    with { x }
  }
```

The old form `NAME|text` gets the new spelling.

```text
error: the `|` form is gone
 --> program:5
  |
5 |   with|with|x
  |   ^^^^^
note: a field has its value in braces
help: write
  with { with|x }
```

Several files in a `move` are an error, with exit code `3`.

```text
error: a move has more than one source file
 --> program:4
  |
4 |     b.txt
  |     ^^^^^
help: write one statement for each file
```
The reply then shows the form of `move`, as in the next example.

A layout mistake is a program that `tx` can read, but with a different
layout. Four spaces before a field is one example.
The reply holds the program in the one accepted layout.
Send that program.

```text
error: the layout is not canonical
 --> program:2
  |
2 |     file { f.txt }
  | ^^^^^^^^^^^^^^^^^^ write `  file { f.txt }`
help: tx read your program as the program below; send it
replace {
  file { f.txt }
  target { line }
  where { bravo }
  with { x }
}
```

A field in the wrong place has no single correction.
The reply then shows the form of the verb after the errors.
`tx exec --help` prints the same text for all verbs.

```text
error: expected `target`
 --> program:3
  |
3 |   find { bravo }
  |   ^^^^ found `find`

note: the form of sub
  sub {
    file { PATH }
    SCOPE
    find { PATTERN }
    with { TEXT }
    expect { N }
  }

SCOPE is one of:
  target { all lines }   the file field can then name several paths
  TARGET
```
The reply then lists the forms of TARGET, as `tx exec --help` does.

A line that is not the notation gets a message of its own.
Examples are a markdown fence, a comment, JSON, and a line number from a
read.
A verb that the notation does not have gets the statement to write.

```text
error: unknown verb `append`
 --> program:1
  |
1 | append {
  | ^^^^^^
help: write an insert at the end of the file
insert {
  file { PATH }
  place { after last line }
  with { TEXT }
}
```

Other errors have the same shape: an unknown field, a field that the verb
does not take, a field twice, a field in the wrong order, an empty block,
a value line with too little indent, and a block with no closing `}`.
Each has a `help:` line with the canonical spelling.

## Exit codes

`tx exec` uses these exit codes.
A program that does not parse returns `3`, before it selects any line.
If several statements fail, the exit code is the code of the first error.

| Code | Meaning |
| --- | --- |
| `0` | `tx` staged the program. |
| `2` | A selection or a check failed: a `where` field located zero or several lines, an `expect` or anchor mismatch, overlapping statements, or a conflict. |
| `3` | The program did not parse, a pattern is not valid, or a file is missing. |
| `4` | A staged file changed on disk. |

## Known limit

A `block` starts at the located line.
A decorator, an attribute, or a comment above that line is not part of the
block.
`move` and `delete` leave those lines in the file.
For such a block, read first and use `lines N..N`.

## What version 0 leaves out

Version 0 holds proven needs only.
A need is proven if a measured task uses it, or if the removed single-edit
commands had it.
These items wait for a task that proves the need:

- `each`, which applies one statement to every located line or block.
- `expect any`, which accepts a substitution count that is not known.
- A regular expression in `where`, and literal text in `find`.
- Creating a file in a program, copy, and file rename.
- A block together with the lines above it.
- A target inside one block, for verbs other than `sub`.
- A statement that adds text only if the text is absent.

These items are not planned: variables, conditions, functions, loops,
patterns across lines, anchor snapping, and paths with a space.
`tx find`, `tx peek`, and `tx commit` stay as commands.
The [decision record][adr] explains why the notation exists and what
evidence supports it today.

[adr]: https://github.com/janbjorge/tx/blob/main/docs/adr/0011-edit-programs-use-a-strict-notation.md
