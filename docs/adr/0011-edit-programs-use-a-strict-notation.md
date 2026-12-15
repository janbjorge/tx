# ADR-0011: Edit programs use a strict notation

Status: Accepted 2026-12-10; revised 2026-12-15

## Context

Agents often need several edits that succeed together.
The removed `tx batch` took JSON, and each operation needed a line number
from a read.
That read costs one turn. In the project cost model, the number of turns
controls most of the cost.

The [notation research][research] reports three findings. A short syntax
reference with worked examples teaches a new notation best. A strict check
helps when the error carries the repair. A compact notation loses accuracy.

The cost evidence in the draft [task corpus][corpus] does not support
the notation today.
The [turn model][model] holds the cost reasoning. It is a model, and no
agent trial tested it. The owner decided on 2026-12-10 to build the
notation anyway, and then to adopt it without a trial. The bet is this: if
many agents use `tx`, later models learn the notation in training, and the
teaching cost goes away. No measurement gates the notation.

## Decision

`tx exec [--intent TEXT] [--diff]` reads an edit program from stdin. The
program stages as one transaction, or it stages nothing. One `tx undo`
reverts the program.

The owner decided on 2026-12-10 to remove the single-edit commands
`replace`, `insert`, `delete`, `move`, and `sub`. The project is
pre-alpha, and breaking changes are accepted. `exec` is the edit command
for agents and people. The owner then removed `tx batch` and its JSON
ops on 2026-12-10. `exec` is the only edit interface, also for scripts.

The notation has one spelling for each meaning. It has no braces. `parse`
reads a program line by line and does not repair it: a program in a wrong
form is an error. Layout carries no meaning. Leading spaces, and empty
lines between statements and between fields, do not count, so a heredoc
that is indented as a whole reads the same. A program ends with the line
`end`. A program that is cut off has no `end` and fails. Verbs, field
names, the words of a target or a place, and `@v` are lowercase only. Any
other case is an error.

An error is written for the repair. It has the shape of a Rust compiler
diagnostic, because agents know that shape: a headline, the program line
with a caret, notes, and help. The help holds the text to write, as raw
program lines. One reply lists an error for each statement that fails. A
selection error shows the file lines that the repair needs. A program in
the old brace form gets the same statement in the pipe notation. Colour
and error codes are not used (ADR-0004).

A statement is a verb line and its fields. A field is a field name alone on
its line, and then one or more text lines. A text line starts with `| `, a
pipe and one space. The text of the line is everything after that leader,
exact: leading and trailing spaces, tabs, braces, quotes, `$`,
backslashes, and `|` are all text. An empty line of text is `|` or `| `.
A `|` followed by any other character is an error. A value has no quotes,
no escapes, and no custom delimiters. A blank line between two text lines
of one field is an error. Text after a verb or a field name is an error. A
statement ends at the next verb line or at `end`. `tx` writes text as
written, for every verb: it does not align, dedent, or reindent it. Each
field appears at most one time, in a fixed order. A statement cannot
contain a statement. A field takes one line, except `file` (one or more
paths) and `with` (one or more lines in `replace`, `insert`, and
`create`; one line in `sub`). An empty `where`, `from`, `until`, or
`find` is an error. The `to` field of `move` is the destination file,
also for a move inside one file. The `place` after it is the destination
place. A field before `to` describes the source, and a field after it
describes the destination, so a `move` can hold two `where` fields.

A `file` field takes one or more paths, one on each line. The statement
runs once for each file. Each file must match as a single file does, and
a failure in one file rejects the program. `expect` of a `sub` counts
across all files. `move` takes one source file.

Every statement sees the content before the program. Statements that
change the same line, or insert at the same place, reject the program. The
order of statements has no meaning.
An empty file has two places, so one insert can go before the other.

Targets use literal text. A `where` field locates exactly one line, and a
block starts at that line. Zero or several lines reject the program. This
adds no language parser. A numbered span uses `lines N..N` with `first`
and `last` anchors. A wrong anchor rejects the program.
A numbered span may leave out the version in `file`. `tx` then accepts
the span only when every version since the file loaded gives the same
lines. Otherwise it refuses and asks for the version.
Every other target may name a version too. `tx` then checks the lines
that the statement locates for edits by other actors since that version.
A `create` names a new file and takes no version.
A `region` runs from the one line that `from` locates down to the line
above the first line below it that contains the `until` text.

The parser lives in `tx-lang`, a pure crate with no dependencies. Only
`tx-app` uses it. The CLI passes the program to `tx-app` as plain text.
`tx-lang` also holds the reference text of the notation. `tx exec --help`
prints it and parse errors quote it, so the help and the errors cannot
disagree. `tx-app` exports the text to the CLI.

Version 0 holds proven needs only. A need is proven if a measured task
uses it, or if the removed single-edit commands had it.
[The guide](../exec.md) lists what waits.
A [scan of agent transcripts][scan] proved the need for `region` on
2026-12-10. Agents had cut text between two located lines in 408 scripts.

Rejected alternatives:

- JSON ops, as the removed `tx batch` took: each operation needs a number
  from a read, and agents must escape every quote and newline in the text.
- `tx batch` beside `exec` for scripts: two edit interfaces had two sets
  of rules. A script can send a program to `tx exec`.
- An embedded scripting language, or a library in Python or JavaScript: it
  adds an interpreter, and v0 has no loops or conditions to run. A script
  that calls `tx exec` stays possible. No measurement compares the two.
- Quoted text with escapes: code holds quotes, `$`, and backslashes, and
  each escape rule is one more rule to get wrong.
- Statements that see earlier results: the meaning of a statement would
  depend on the order, and an error would be harder to locate.
- Nesting in v0: no measured task needs it. A flat program is easier to
  print in one canonical form.

## Consequences

- An agent can move code and fix an import in one request with no read.
- An agent that writes a wrong form gets an error with the text to write.
  `tx` does not repair the program.
- Teaching cost is real today. The notation is longer than a flag where no
  read turn goes away, and the evidence does not yet show a net gain.
- The bet can fail. No agent trial measured the notation before adoption.
  A later measurement can show no gain. A later decision then settles the
  future of the notation.
- `exec` is the only edit interface, for agents, people, and scripts.
- Conveniences left the CLI with the removed commands and `tx batch`. A
  `sub` statement always needs `expect`. `replace` and `insert` write
  their text as written: `tx` does not align it to the indent of the target
  (2026-12-15, see History). A numbered span never moves to a nearby line.
- A `where` that several lines contain takes the one line whose whole
  text it is, apart from spaces at its edges; the reply has a note. The
  writer copied that line. With two such lines, or none, `tx` refuses
  (2026-12-14: 144 first programs of the Haiku XL run were refused for
  a `where` with several lines; an offline replay takes the line the
  agent meant in 30 of them: 26 gains and 3 equal to the agent's own
  fix. The 30th result differs only in the indent of the agent's text).
- A `sub` `with` is a regex template, but agents write it as plain text.
  `tx` reads a reference that names no group in three cases, and the reply
  has a note: `$name` or `${name}` when the pattern has no group at all
  (a shell or PHP variable); `${...}` with a text that is no name, such as
  `${(k)map}`, which the regex crate also keeps as text; and `$1text` when
  the pattern has group 1, as `${1}text`. `tx` refuses all other names: a
  pattern with groups can have a typo, and `$5` or `$10` can be a group
  number (2026-12-14: 29 first programs of the Haiku XL run were refused
  for an undefined group; an offline replay accepts 27 of them: 24 gains,
  1 equal to the agent's own fix, and 2 misread by the indent of an
  `insert`, not by this rule. The 2 left write a `with` that drops
  an indent. No regression in 800 programs that passed before).
- A block does not include the lines above it, such as a decorator.

## Design rules

The Zen of Python guided each choice. These rules follow from it.

1. One meaning. The name of a field gives its role.
2. One spelling. No aliases, abbreviations, or optional keywords exist.
3. Fixed order. The fields of a statement have one order.
4. Required or forbidden. No field is optional.
5. No hidden state. Each statement names its file.
6. No guesses. A target with zero matches is an error. So is a target
   with several matches, unless one line has exactly the `where` text.
7. Flat. A statement is a verb line and its fields, and statements do not
   nest.
8. Words for operations. A symbol only marks a line of text.
9. Raw text. Text has no escape sequences. Every line of text has one raw
   form after the leader `| `, and a brace is an ordinary character.
10. Useful rejection. An error gives the line, the problem, and the text
    to write.
11. Fail loud. `tx` does not repair a program. A program with no `end`
    line fails.

The parser enforces rules 2, 3, 4, and 7. It does not need the input to
equal the canonical print.

## Choices and their alternatives

Each row is one choice of version 0 and the alternative that lost.
No agent trial compared them. Change a row only with new evidence.

| Choice | Alternative |
| --- | --- |
| Field lines and text lines, with no braces | A brace group with one field on each line, and one statement line with text lines below it |
| Every text line starts with a pipe and a space and runs raw to the line end | A value in braces, one line or a block, and the inline form `NAME \| value` |
| Raw text on every line: a brace is text, and a pipe alone is an empty line | Escapes for a brace, a ban on braces in a one-line value, and a block for braces that do not pair |
| A program ends with the line `end` | A program that ends with its input, so a cut-off program can stage |
| A wrong form is an error | A repair that reads a slip as the likely meaning |
| One name for a field with many lines | A name on each text line |
| Several paths in one `file` field | A separate statement for each file |
| `all lines` as a necessary scope line | No scope line for a full file |
| Blank lines between statements and between fields do not count | One empty line between statements, or no empty lines |
| Leading spaces on a structure line do not count, and text is exact | Exactly two spaces before each line, and text aligned to the target |
| No anchor snapping | A snap to a unique match within two lines |
| Statements see the content before the program | Statements see earlier results |
| `PATH@vN` as `tx` prints it | A `version N` line |
| Reads and `commit` as commands | Statements for them |
| A located line or block as the scope of `sub` | `all lines` and `lines N..N` only |
| `region` ends above the `until` line | A region that includes the `until` line |
| Errors in the shape of a Rust compiler diagnostic | One sentence for each error |

The row on reads is open. The owner asked on 2026-12-10 if `find` and
`peek` belong in a program, and no decision followed.

## History

The owner adopted the notation on 2026-12-10 and closed the working plan.
The plan and the design notes are in the git history, as `plan.md` and
`notation.md` at commit `5c76f35`.
The [task corpus][corpus] and the [turn model][model] hold the evidence.

On 2026-12-10, a program wrote `with|with|x` and `tx` staged `with|x` as
file text. Text ran raw to the end of the line, so the parser could not
tell a field name in the text from a field. A one-off check for a repeated
name would close this case and leave the cause. The cause is the raw text
to the end of the line. The notation now puts each value in braces, as
`NAME { value }` or a block. A brace in the text goes in a block, so
`with { with { x } }` is an error. The same change lets one statement
take several files in `file`. That rule sent every one-line value that holds
a brace to a block.

On 2026-12-11, the owner narrowed that rule. Agents hit it often. Of 337
real one-line `with` values, the old rule moves 56 to a block (16.6%). The
new guard moves 17 (5.0%). The guard refuses every extra closer. It also
refuses a forgotten closer, except in the case below. `tx` finds the text
by position, and the guard checks the one place where a slip changes that
text. Each refusal that has
two readings shows both, and each fix is the canonical print, so `tx`
accepts it.

Two risks remain. One extra space inside the text, after `{`, gives another
valid value, and no check can see it. A value that really ends with ` }`,
written on one line without its closer, stays silent. This case is rare.

On 2026-12-12, the owner removed the brace guard. `tx` no longer refuses a
one-line value that ends with ` }` or has a different number of `{` and
`}`. A [single-shot test][notation] gave 21 tasks with braces to one
model, two times each. `tx` refused 16 of the 42 programs for the form of
a value: 14 for braces that do not match, 1 for a value that ends with
` }`, and 1 for a block of one line. With each value read as written, 12
of the 16 programs gave the correct files. The guard refused more correct
edits than slips.

This adds silent cases to the two above. An extra ` }` at the end of a
field becomes text. A field that lacks its closer loses the last ` }` of
its text. `tx` reports neither case. In the test, 2 of the 16 programs
staged wrong files under this reading. Both had a wrong indent and
correct braces. The guard for a leading field name stays, so
`with { with { x } }` is still an error.

A second run of the test used the new parser and the new help text on the
same tasks. Refusals for the form of a value went from 16 of 42 programs
to 1. Correct first programs went from 20 of 42 to 26. That gain is not
significant (sign test by task, p = 0.388).

On 2026-12-12, the owner let an empty line hold spaces. An agent often
gives a blank line of a block the indent of the lines around it, and `tx`
refused that line. In a [run of 186 tasks][loop], `tx` refused 65 of 558
first programs for this reason only. With the spaces removed, 59 of the
65 gave the correct files. A line of spaces that is not longer than the
indent of its block holds no text, so `tx` reads it as an empty line. The
same holds for the empty line between statements. The printer still
writes an empty line with no spaces.

On 2026-12-12, the owner gave an empty value the one-line form
`NAME { }`, and gave an empty `first` or `last` a meaning: the line has
no text. Before, an empty value was a block with one empty line, and an
empty `first` or `last` was an error. A span that starts or ends at a
blank line had no valid program: `last { }` got "write
`last { VALUE }`", `last {  }` got "an empty value goes in a block", and
the block got "the text of `last` is empty". In [agent runs][agent] on
42 tasks, 16 of the 99 refused `tx exec` calls held an empty `first` or
`last`, in 9 of 84 runs. The agents wrote it on one line 17 times and
as a block 4 times. The block with one empty line and `NAME {  }` are
now errors, and each names `NAME { }`. `with { }` is one empty line. An
empty `where`, `from`, `until`, or `find` stays an error. One more case
is silent: `with { }`, written for a line that is `}`, gives an empty
line.

On 2026-12-13, the owner added the `create` verb (decision D6 of the
roadmap). In the [agent runs][agent], 6 of the 10 failed runs were the 3
tasks that add a file, and `tx` had no program for them. `create` takes
one path and the lines of the file in `with`. `tx` refuses the path when
a file has it, on disk or in a staged `create`. It refuses an empty
`with`, so an empty file has no spelling. Another statement of the same
program cannot edit the new file, so each new file has one spelling.

On 2026-12-13, the owner let the `with` of `replace`, `insert`, and
`create` hold one line in a block. In an agent run of 208 tasks, two runs
each, `tx` refused the first `tx exec` of 133 of 396 runs. The programs of
40 of these runs held a block of one line, and all 60 such blocks were a
`with`. With the help of `tx` applied, the first program of 18 of these
runs gave the correct files. The printer still writes the one-line form.
The `with` of `sub` is one replacement text, so its block of one line
stays an error. A block of one empty line, and a block of one line in any
other field, also stay errors.

On 2026-12-13, the owner allowed a version in `file` for every target.
Before, a version was an error for each target but `lines N..N`. `tx find`
prints `PATH@vN`, and agents copy it. In the same agent run, 21 of the 133
refused first programs held a version on another target, and 18 of the 29
such errors were on `insert`. With the help of `tx` applied, the first
program of 15 of these runs gave the correct files. The version now names
the read that the statement comes from. For a text target, `tx` checks
for edits by other actors since that version, in place of the last read.
`insert`, `sub`, and the destination of `move` have no read check of
their own, and a version adds one. An edge of the file locates no lines,
so there `tx` checks only that the version exists. Edits of the same
actor never conflict. A version in `create` stays an error.

On 2026-12-11, the owner let a `lines N..N` span leave out the version.
The latest agent trial ([summary][guard]) had one refusal above all
others: "`lines N..N` needs a version", in 9 of 24 rejects. In the
transcripts, 14 replies hold this refusal. In 13 of them, the agent
had read the file with `tx`. In 11, its next call was a `tx exec`
that added the version.
If no edit since the file loaded moved or changed those lines, every
version gives the same lines, and the version adds nothing. `tx` tries
each version from the load version to the current version. It uses the
span when all of them agree.
If an edit did move or change the lines, the version is real
information, and `tx` refuses with the same headline. It also refuses
when the history does not reach the load version, after a reload or a
prune. `PATH@3`, a version without the `v`, stays an error.

On 2026-12-13, the owner let a place of one line leave out `first` and
`last`, as in `place { after lines 7..7 }`. In a Haiku run of 554 tasks,
"expected `first`" was the top refusal, 39 of 159, and each one was an
insert at a place of one line; 35 had neither anchor. The line number and
the version name the line, and the reply shows the lines around the
insert. A wider span, a lone anchor and every `target { lines N..N }`
still need both.

On 2026-12-14, the owner let a `sub` leave out its anchor. A Haiku XL run
had 240 first programs of this kind: 163 had `target { line }` with no
`where`, and 77 had `target { lines N..N }` with no `first` and `last`.
Now `target { line }` with no `where` means the one line that `find`
matches. `expect` checks the count, and several matching lines are an
error. A span of one line may leave out `first` and `last`. `tx` refuses
a sub of the found line when `find` takes the indent and `with` gives
none back: 4 of the replayed programs did this. An offline replay of the
240 programs accepts 207 with the right result, 5 as the agent fixed
them and 1 in part. 4 results are wrong because of the agent's own
`with` text, not the anchor. 23 are still refused: 10 are spans of
several lines, which still need `first` and `last`.

On 2026-12-15, the owner replaced the brace notation with the pipe notation
and removed the repairs. In the Haiku XL run (10,097 tasks), 83.3% of first
programs passed. Of 1,878 refusals, about 45% were form errors in `{ ... }`
fields: 240 for a `with` value with too little indent, 284 for a bad
one-line value in braces, 126 for a layout that was not canonical, 71 for an
unclosed `with {` block, 55 for a space before `}`, 24 for a value that
starts with a field name and `{`, 23 for a one-line value written as a
block, and 15 for an empty line inside a statement. The cause is that a
brace is both `tx` punctuation and text of the target language. Without an
AST parser (ADR-0002), the parser needed exact column indent and a
byte-exact round-trip check, and each slip either rejected a right program
or needed a repair rule. An inline form, `NAME | value`, only moves the
collision: `with | with | x` and a `}` that closes a statement read as
valid programs with another meaning. The new notation has no braces and no
inline form. Each line is a verb line, a field line, a text line, or
`end`. Text is exact for every verb. A program ends with `end`, so a
cut-off program fails. Case is strict.

The change removed every repair that earlier rows of this record added.
Each read a slip as the likely meaning. Each came from an offline replay of
a Haiku XL run, with the counts of that replay (2026-12-13 and 2026-12-14):

- the drop of an indent that every line of the program shares (9 of 159
  refusals);
- the drop of a block margin, and the read of a short `with` line as
  written (112 refused, 72 more accepted; 141 refused, 28 accepted);
- the drop of an extra indent in the lines of a statement, and any indent
  for a one-line field (115 refused, 33 accepted; 81 refused, 35 gains);
- the shift of `insert` lines that sat two spaces too deep (242 tasks
  accepted with a wrong result, 66 of them at the wrong indent);
- the read of a slip in the braces of a one-line field (292 refused, 226
  accepted), and the end of an `insert` or `create` block at a `}` with
  the margin (59 refused, 23 accepted);
- the alignment of `replace` text to the indent of the first target line,
  and of `insert` text to the indent of its target;
- the read of fields of the wrong shape (84 refused, 69 accepted).

A program in the old brace form now gets an error that shows the same
statement in the pipe notation.

[research]: https://github.com/janbjorge/tx/blob/main/research/AGENT_NOTATIONS.md
[model]: https://github.com/janbjorge/tx/blob/main/research/TURN_MODEL_2026-12-10.md
[corpus]: https://github.com/janbjorge/tx/blob/main/research/TASK_CORPUS_2026-12-10.md
[scan]: https://github.com/janbjorge/tx/blob/main/research/BYPASS_SCAN_2026-12-10.md
[guard]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-11-guard/trial/summary.md
[notation]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-single-shot-notation/REPORT.md
[loop]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-single-shot-loop/REPORT.md
[agent]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-agent-after-fixes/REPORT.md
