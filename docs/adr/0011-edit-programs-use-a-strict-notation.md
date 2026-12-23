# ADR-0011: Edit programs use a strict notation

Status: Accepted 2026-12-10; revised 2026-12-23

## Context

Agents often need several edits that succeed together. The removed
`tx batch` took JSON, and each operation needed a line number from a read.
That read costs one turn. In the project cost model, the number of turns
controls most of the cost ([turn model][model]).

A notation that is not in the training data fails first. A short reference
and errors that carry the repair help most ([notation research][research]).
A form near the training data does better than a new one.

The [call notation trials][trials] compared the pipe notation with a form
that looks like Python. On Haiku, the Python form had more accepted first
programs, more clean tasks, and less cost. It did not give more right
results. On Sonnet the two tied. Each arm ran one time.

## Decision

`tx exec [--intent TEXT] [--diff]` reads a program in call notation from
stdin. The program stages as one transaction, or it stages nothing. One
`tx undo` reverts the program. `exec` is the only edit interface, for
agents, people, and scripts.

```text
replace(file, old, new)
replace(file | files, find, new)
delete(file, old)
insert(file, after | before | at, new)
move(file, old, [to,] after | before | at)
create(file, new)
delete_file(file)
rename_file(file, to)
```

Arguments are always named and always in this order. `to` is only for a
move to another file. `at` is `"top"` or `"bottom"`. `files` holds one or
more paths. `start` and `end` can take the place of `old`. A program is one
or more calls, and it ends with its input. An empty program is an error.

The notation looks like Python because models write Python well. `tx` reads
it and never runs it. There are no variables, loops, comments, or imports.
An interpreter would add code that runs, and no task needs it.

Code stands in a raw block:

```text
replace(
    file="client.rs",
    old=r"""
fn timeout(secs: u64) -> u64 {
    secs
""",
    new=r"""
fn timeout(secs: u64) -> u64 {
    secs.clamp(1, 30)
""",
)
```

A block ends at the first line that starts with `""",`. All other quotes are
code. Python ends a string at the first `"""`. `tx` does not, because code
holds docstrings and quoted text, and no escape must be needed. Text is
exact: `tx` does not align or reindent it. `find`, and the `new` with it,
stand on one line with their quotes. Code on the line of the opening quotes
of a block is refused, because it hides the first line of the block.

One second spelling exists. `r'''` and `'''` work as `r"""` does, for code
that has a line that starts with `""",`. Help and errors show `r"""` in all
other cases.

### One replace

`replace` has two forms. With `old`, or `start` and `end`, it changes whole
lines in exactly one place of one file. With `find`, it changes each match
of a regular expression. A second verb `sub` had the pattern form
until 2026-12-23. `tx` refuses it like any unknown call.

The reason is one verb for one idea: the arguments name the form. In 90
Haiku tasks for each arm (45 renames, 45 function bodies), one `replace` had
87 right results and `sub` had 85. The first program was accepted and right
in 84 tasks against 80, a gap that can be chance. No agent mixed the forms.
The raw data is on one machine and not in the repository.

The cost: `replace` now has two sets of rules, and `tx` refuses a call that
mixes them.

At first `find` took only `files`, a list. In 1,000 Haiku tasks on real
commits, 18 programs wrote `file="PATH"` with `find` and were refused. Every
other call has `file`, so `find` now takes `file` too, and `files` for
several files. A list with one path still works, and `tx` prints it as
`file`.

### Whole files

`delete_file` removes a file and `rename_file` gives it another path. In the
35 repositories of the corpus, 3.6% of the commits (3,054 of 84,653) delete
a file or rename it with no change. Before 2026-12-23 an agent used `rm` or
`git mv` on the disk, so `tx run` could not test the change and `tx undo`
could not take it back. The count script is not in the repository.

- A separate name is safer than `delete(file)` with no `old`. That is the
  error for a forgotten argument, and it must not delete a file.
- A program has no other edit of a file that it deletes or renames. The edit
  would have two paths to name, or lines that nobody sees.
- A rename is a deletion and a new file with the same bytes and mode. A
  commit can write the new path alone. `tx` refuses to commit the old path
  alone: that removes the file while its only copy is staged.
- A deletion drops lines that the program does not quote. `tx` therefore
  refuses it while another actor has staged edits in the file, and checks
  the whole file for changes since the last read.

The cost: a rename with an edit takes two programs.

### Why blocks keep the r

A backslash in a block is a backslash. Models still write `"""` as Python,
where a backslash needs a second one. In 99 Haiku runs on code with
backslashes, 28 runs doubled a backslash without the `r`, and 0 runs did
with it. This raw data is not in the repository either.

### No end line

A program ended with the line `stage()` until 2026-12-23. In 1,278 recorded
runs with 1,559 programs, the line was missing 0 times and never caught a cut
program. It looked like an action, but `tx exec` stages in any case. `tx` now
refuses the line like any unknown call, and says to remove it.

The cost: `tx` accepts a program that is cut exactly between two calls. The
edits are only staged, the reply has one `OK` line for each call, and
`tx undo` removes them. A cut inside a call or a block is still refused. The
raw data is not in the repository.

### Short help

`tx exec --help` prints one short page. `tx help <call>` prints the details
of one call. In 100 Haiku tasks, the first short page had 79 right with the
first program accepted, against 90 for the long page. It had no example with
a block of one line. With that example it had 94. All three pages had 99
right at the end. The gap between 94 and 90 can be chance, and the second
short page was made after the first run on the same tasks. The raw data is
not in the repository.

### Targets

`old`, `start`, `after`, and `before` are whole lines, and each must be in
exactly one place. `end` is the first match below `start`. A span holds
both. Zero or several places reject the program, and the error lists what
the repair needs. No call takes a line number.

### Several agents

Programs have no versions. A quoted line must match the text of the buffer,
so a change by another agent to a quoted line makes the program fail. The
middle of a `start` and `end` span is not quoted. `tx` therefore checks the
span for edits by other actors since the last read of this actor, and a hit
is a conflict.

The check misses a change in two known cases. In one, the agent never read
the file, so there is no last read to compare with. In the other, the agent
read another part of the file after the change.

### Other rules

Every call sees the files as they were before the program. Calls that change
the same line, or insert at the same place, reject the program. `create`
names a path that no file has, and the same program cannot edit that file.
An empty `new` is refused, except with `find`: `delete` removes lines.

With `find`, `replace` changes each match on all lines of each file. Each
file must have a match, and a pattern call that changes nothing is an error.
The reply gives the count, so no call states one. `new` writes a group as
`$1` or `${name}`.
`\1` is refused.

The parser lives in `tx-lang`, a pure crate with no dependencies. Only
`tx-app` uses it. `tx-lang` also holds the reference text that
`tx exec --help` prints and errors quote, and the help page of each call. An
error gives the program line,
a caret where it is clear, and help lines to write. The parser stops at the
first syntax error. When the syntax is right, `tx` reports every call that
fails.

Version 0 holds proven needs only. A need is proven if a measured task uses
it, or if the removed single-edit commands had it.

## Dropped

The pipe notation had these, and call notation does not:

- One edit over several files, except with a pattern. Write one call for each
  file.
- A pattern inside one function, block, or span.
- Blocks selected by their first line, and regions. Use `start` and `end`.
  `tx peek` still reads a block (ADR-0002).
- Line numbers, versions in paths, and the `expect` count.

No compatibility layer and no converter exist. The project is pre-alpha, and
two notations would mean two sets of rules. A pipe program gets the normal
errors.

## Rejected alternatives

- The pipe notation: a pipe before every text line, field lines, and `end`.
  It had more refused programs and more help text (203 lines against 85).
- A brace notation: a brace is also text of the target language.
- JSON ops, as `tx batch` took: agents must escape every quote and newline.
- Running the program as Python, or a library: it adds an interpreter.
- Python string rules: a docstring ends the string, and then needs an
  escape or a second quote kind.
- Calls that see earlier results: the meaning would depend on the order.
- Versions on each call: quoted text already states what the agent expects
  to find.
- A second verb `sub` for patterns: see One replace.
- Blocks with no `r`: see Why blocks keep the r.
- A repair that reads a slip as the likely meaning: see History.
- A `stage()` line at the end of each program: see No end line.

## Consequences

- An agent can move code and fix an import in one request with no read.
- An agent that writes a wrong form gets an error with the text to write.
- Two limits are known. Code that needs both quote kinds cannot stand in one
  block. A path with a double quote or a backslash has no spelling.
- A long target must be quoted in full, or given as `start` and `end`.
- `tx` still reads a group reference that names no group as text in three
  cases, and the reply has a note: `$name` or `${name}` when the pattern has
  no group, `${...}` with a text that is no name, and `$1text` when the
  pattern has group 1. Agents write `new` as plain text, and shell and PHP
  variables look like group names.
- `replace` has two sets of rules, and a mixed call is refused.
- A program that is cut between two calls stages a part of the edit.
- The evidence does not cover several agents on one file, long tasks with
  many edits, or models of other vendors.

## Design rules

1. One meaning. The name of an argument gives its role.
2. One spelling. No aliases or optional words. `r'''` is the one exception.
3. Fixed order. The arguments of a call have one order.
4. No hidden state. Each call names its file.
5. No guesses. A target with zero or several places is an error.
6. Flat. A call does not hold a call.
7. Raw text. Blocks have no escape sequences.
8. Useful rejection. An error gives the line, the problem, and the text to
   write.
9. Fail loud. `tx` does not repair a program.

## Choices and their alternatives

| Choice | Alternative |
| --- | --- |
| Calls that look like Python, read and never run | Field lines with a pipe before each text line |
| Named arguments in a fixed order | Positional arguments, or any order |
| A block ends at a line that starts with `""",` | The Python rule: the first `"""` ends the string |
| `r'''` for code with such a line | Escapes, or a custom delimiter |
| Quoted whole lines locate the target | Line numbers with anchors, or block selectors |
| `start` and `end` for a long span | Quoting every line |
| No versions; match plus a read check | `PATH@vN` on each call |
| A pattern call reports the count | A required `expect` argument |
| One `replace` with two forms | A second verb `sub` |
| A program ends with its input | A `stage()` line at the end |
| Calls see the content before the program | Calls see earlier results |
| Reads and `commit` as commands | Calls for them |

The row on reads is open. The owner asked on 2026-12-10 if `find` and
`peek` belong in a program, and no decision followed.

## History

The owner adopted a strict notation on 2026-12-10, replaced its braces with
pipes on 2026-12-15, replaced pipes with calls on 2026-12-22, and merged
`sub` into `replace` on 2026-12-23. The `stage()` line was removed on the
same day. The older text of this record, with its measurements, is in the
git history.

Two lessons still hold. First, punctuation that is also target code makes
slips that need repair rules. Braces did this. So block text is raw, and
only one line form ends a block. Second, repairs that read a slip as the
likely meaning staged wrong files in replays. So `tx` refuses the program
and says what to write.

[research]: https://github.com/janbjorge/tx/blob/main/research/AGENT_NOTATIONS.md
[model]: https://github.com/janbjorge/tx/blob/main/research/TURN_MODEL_2026-12-10.md
[trials]: https://github.com/janbjorge/tx/blob/main/research/CALL_NOTATION_2026-12-22.md
