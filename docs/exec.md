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
tx exec [--intent <TEXT>] [--diff] < program
```

The `--intent` flag records why the change is necessary.
The `--diff` flag adds the full diff after the report lines.
`tx exec --help` prints the notation: each verb, each part, and one example.

A program that moves a function and corrects an import, without a read:

```text
tx exec <<'TX'
move {
  file pipeline.py
  block indent
  where|def parse_kv_pairs(
  to file parsers.py
  to after last line
}

sub {
  file pipeline.py
  all lines
  find|^(from parsers import .*)$
  with|$1, parse_kv_pairs
  expect 1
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
A `where|` line or a `sub` statement needs no read at all.

If the program fails, the reply lists each failing statement.
One more request corrects all of them.
Split a change into several programs only when an edit depends on
output that you must read first.

## The synopsis

A program is a list of statements, one for each change.
Each statement selects lines and gives a payload.
Each statement has the layout of the first block below.
The other lines name the parts that each verb takes.

```text
verb {
  file
  selection
  payload
}

verb       selection    payload
replace    target       new
delete     target
insert     place        new
move       target       to
sub        scope        change

file       file path [path ...]

target     lines N..N           first|text and last|text below it
           line                 where|text below it
           block kind           where|text below it
           region               from|text and until|text below it

place      before target
           after target
           before first line
           after last line

scope      all lines
           target

new        with|text            one or more lines

to         to file path         to place below it

change     find|pattern         with|text and expect N below it

kind       indent, brace, bracket, paren, para
path       src/a.py, or src/a.py@v3 when the target is lines N..N
N          1, 147: a whole number above 0 with no leading zero
text       raw characters to the end of the line
pattern    a regular expression, as tx find reads it
```

`[ ]` marks an optional part and `...` marks a repeat.
A `|` and a brace are always literal.
Each alternative is on its own line.

## The rules

The notation has one spelling for each meaning, and `tx` infers nothing.
The parser accepts a program only if the canonical print of the result
equals the input byte for byte.
Anything that the synopsis does not show is an error.
The table lists the rules that the synopsis cannot show.

| Of | Rule |
| --- | --- |
| Layout | Verb, one space, `{`. Then each line with two spaces first. Then `}`. One space between words. No space before `\|` or at a line end. |
| A program | One or more statements, with one empty line between them. No other empty line. A line end closes the program. |
| Order | The lines of a statement have the order of the synopsis. |
| Words | Lowercase. No comments. `tx exec --intent "..."` gives the reason. |
| Braces | A statement cannot contain a statement. A brace in text is an ordinary character. |
| Paths | Relative to the workspace root, with no space. Several paths only with `all lines`. |
| `@vN` | Necessary with `lines N..N`. An error with each other target. |
| `lines N..N` | The first number is not above the second. One line is `lines 5..5`. |
| `where\|` | Locates exactly one line. Zero or several is an error. |
| `from\|`, `until\|` | `from\|` locates exactly one line. `until\|` takes the first line below it that contains the text. No such line is an error. |
| `to` | Each line of the destination starts with `to`, also its locating lines. |
| Text | Starts after the first `\|` of the line and runs to the line end. A later `\|` is an ordinary character: `with\|a \| b` gives `a \| b`. Spaces at the end are part of the text. |
| Empty text | Valid only after `with\|`, where it gives an empty line. |
| Shell | Quote the heredoc delimiter: `<<'TX'`. Without the quotes, the shell changes `$` and backslashes in the text. |
| `with\|` in `sub` | Exactly one line. `$1` and `${name}` are groups and `$$` is one dollar sign. A group that the pattern does not define is an error. Write `${1}_x`, not `$1_x`. |
| `expect` | Only in `sub`, as its last line. |

## What a program means

Each statement sees the files as they are before the program.
The order of statements has no meaning.
Two statements that change the same line reject the program.
Two inserts at the same place also reject it.
An empty file has two places: `before first line` and `after last line`.
The first one goes before the second one.
`tx` stages all statements, or it stages nothing.

| Of | Meaning |
| --- | --- |
| `where\|` | Locates the one line that contains the literal text. |
| `first\|`, `last\|` | The first and the last line of the span contain the literal text. |
| `block kind` | The block that starts at the located line. No language parser. |
| `lines N..N` | A span from a read. `tx` moves it across unrelated changes. An overlapping change rejects the program. It does not snap to a nearby line. |
| `region` | From the line that `from\|` locates down to the line above the `until\|` line. The `until\|` line is not part of the region. |
| `line`, `block`, `region` | They use the content at staging. The located lines protect them. |
| `before first line`, `after last line` | The start and the end of the file. No `where\|`. |
| `replace` | Puts the `with\|` lines in the place of the target. `tx` adds no indentation. |
| `delete` | Removes the target. |
| `insert` | Adds the `with\|` lines at the place. |
| `move` | Takes the target to the place, also in a different file. The program does not repeat the text. |
| `sub` | Replaces each match of the pattern in the scope. It works inside lines and is textual. It does not resolve symbols. |
| `expect` | The exact number of substitutions in all files of the statement. A different number rejects the program. |

A program never snaps.
If the text that you wrote is not on the line, the program fails.

## What tx batch still offers

`tx batch` reads JSON ops on stdin.
It is the interface for scripts, and its ops are unchanged.
Three conveniences exist in `tx batch` and not in a program.

- A missed anchor snaps to a unique match within two lines.
- An insert op indents new text to match its anchor line.
- A substitution op needs no expected count.

A program trades these conveniences for one strict spelling.
Write the exact text, the exact indentation, and `expect N`.
Both interfaces stage through the same atomic batch.

## More examples

A numbered `replace` after a read.
The `@v1` comes from the read, and the two anchors check the span.

```text
replace {
  file pricing.py@v1
  lines 147..149
  first|taxed =
  last|return discounted
  with|    clamped_discount = min(max(discount_pct, 0.0), 100.0)
  with|    discounted = subtotal * (1.0 - clamped_discount / 100.0)
  with|    total = discounted * (1.0 + tax_rate)
  with|    return round(total, 2)
}
```

Delete a function that a line locates, and add an import after a line.

```text
delete {
  file legacy.py
  block indent
  where|def _old_helper(
}

insert {
  file parsers.py
  after line
  where|import csv
  with|import json
}
```

Delete a Markdown section up to the next heading.
`until|` takes the first line below the `from|` line, and that line stays.

```text
delete {
  file guide.md
  region
  from|## Old setup
  until|## Usage
}
```

Rename a name in three files, and change one value inside one function.
The `expect` line states how many substitutions you expect.

```text
sub {
  file normalize.py catalog.py routes.py
  all lines
  find|\bnormalize_slug\b
  with|canonicalize_slug
  expect 7
}

sub {
  file client.py
  block indent
  where|def fetch_user(
  find|timeout=5
  with|timeout=15
  expect 1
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
3 |   block indent:2
  |               ^^
help: write
  block indent
  where|TEXT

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
error: `where|a` locates 4 lines of f.txt@v1
 --> program:4
  |
4 |   where|a
  |         ^ must locate exactly 1 line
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
6 |   expect 1
  |          ^ found 5 in f.txt
note: the lines with a match
f.txt@v1
1|alpha
2|bravo
3|charlie
4|delta
help: write this if all 5 are intended, or narrow the scope or the pattern
  expect 5
```

A pattern can match nothing while its characters occur as literal text.
The reply then gives the escaped pattern.

```text
error: the pattern has no match in h.txt
 --> program:4
  |
4 |   find|foo(bar)
  |        ^^^^^^^^ matches nothing as a regular expression
note: the same characters occur 2 times as literal text
help: for literal text write these two lines
  find|foo\(bar\)
  expect 2
```

A layout mistake is a program that `tx` can read, but with a different
layout. Four spaces before a field is one example.
The reply holds the program in the one accepted layout.
Send that program.

```text
error: the layout is not canonical
 --> program:2
  |
2 |     file f.txt
  | ^^^^^^^^^^^^^^ write `  file f.txt`
help: tx read your program as the program below; send it
replace {
  file f.txt
  line
  where|bravo
  with|x
}
```

A field in the wrong place has no single correction.
The reply then shows the form of the verb after the errors.
`tx exec --help` prints the same text for all verbs.

```text
error: expected `all lines`, `lines N..N`, `line`, `block KIND` or `region`
 --> program:3
  |
3 |   find|bravo
  |   ^^^^^^^^^^ found this line

note: the form of sub
  sub {
    file PATH
    SCOPE
    find|PATTERN
    with|TEXT
    expect N
  }
```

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
  file PATH
  after last line
  with|TEXT
}
```

## Exit codes

`tx exec` and `tx batch` share these exit codes.
A program that does not parse returns `3`, before it selects any line.
If several statements fail, the exit code is the code of the first error.

| Code | Meaning |
| --- | --- |
| `0` | `tx` staged the program. |
| `2` | A selection or a check failed: a `where\|` located zero or several lines, an `expect` or anchor mismatch, overlapping statements, or a conflict. |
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
- A regular expression after `where`, and literal text after `find`.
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
