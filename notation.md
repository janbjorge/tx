# Notation for `tx exec`

Status: v0, 2026-12-10. The runtime exists. The decision to build it
is ADR-0011. See [the plan](plan.md).
The form follows the [Straum spec][straum].

v0 holds proven needs only. A need is proven if a measured task uses it,
or if the removed single-edit commands had it. Targets that a text line
locates are also in v0, because they are the hypothesis under test.

## Specification

The specification of the notation lives in [the edit program guide][guide].
It holds the synopsis, the rules, the meaning, the examples, the error
format, and the known limit.
The [decision record][adr] explains why the notation exists.
This file keeps the open questions and the measurements.

## Not in v0

These items wait for a corpus task that proves the need:

- `each`, which applies one statement to every located line or block.
- `expect any`, which accepts a substitution count that is not known.
- A regular expression after `where`, and literal text after `find`.
- New files, copy, and file rename.
- A block together with the lines above it.
- A region between two located lines.
- A target inside one block, for verbs other than `sub`.
- A statement that adds text only if the text is absent.

These items are not planned: variables, conditions, functions, loops,
patterns across lines, anchor snapping, and paths with a space.
`tx find`, `tx peek`, and `tx commit` stay as commands.

## Token counts

Counts use `o200k_base` and include the heredoc lines.
The notation has 24 words. No model wrote these programs.
The request column counts the single-edit commands that the owner removed
on 2026-12-10.

| Task | Removed command request | v0 |
| --- | ---: | ---: |
| Move and import fix | 108, after a read turn | 80 |
| Rename in three files | 21 | 43 |
| Function correction after a read | 91 | 110 |
| Scoped substitution | Not measured | 45 |

v0 is 19 to 22 tokens longer where no read turn goes away.
That is about 4% of one turn. The gain is the removed read turn.

## Decisions to test

Each line gives the choice, then the alternative.

1. Brace groups with one fact on each line; one statement line with
   text lines below it.
2. Text lines with a name and `|`; quoted text with escape rules.
3. A name on each text line; a name on the first line only.
4. `all lines` as a necessary scope line; no scope line for a full file.
5. One empty line between statements; no empty lines.
6. Exactly two spaces before each line; free indentation.
7. No anchor snapping; the snap within two lines that `tx batch` keeps.
8. Statements see the content before the program; statements see
   earlier results.
9. `PATH@vN` as `tx` prints it; a `version N` line.
10. Reads and `commit` as commands; statements for them.
11. A located line or block as the scope of `sub`; `all lines` and
    `lines N..N` only, which keeps one spelling if groups arrive later.

[guide]: docs/exec.md
[adr]: docs/adr/0011-edit-programs-use-a-strict-notation.md
[straum]: https://janbjorge.github.io/straum/spec.html#synopsis
