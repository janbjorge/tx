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

The notation has one spelling for each meaning. `parse` accepts a program
only if the canonical print of the result equals the input byte for byte.
Three exceptions: spaces on an empty line do not count, the `with` of
`replace`, `insert`, and `create` may hold one line in a block, and an
indent that every line of the program shares is dropped (2026-12-13: 9 of
159 refusals in a Haiku run were a heredoc indented as a whole).

An error is written for the repair. It has the shape of a Rust compiler
diagnostic, because agents know that shape: a headline, the program line
with a caret, notes, and help. The help holds the text to write, as raw
program lines. One reply lists an error for each statement that fails. A
selection error shows the file lines that the repair needs. A layout
mistake returns the canonical print of the program. Colour and error
codes are not used (ADR-0004).

A statement is a verb and a brace group. Each line inside it is one
field, and each field is `NAME { value }`. A value of one line uses the
one-line form, braces included. `tx` finds the text by position: it is the
text between `NAME { ` and the last ` }` of the line. `tx` does not count
the braces in the text. An empty value is `NAME { }`, with one space. A
value of one line needs a block when it starts with a field name and
` {`, or ends with a space or a tab.
A block that holds a value that the one-line form can take is an error,
except in the `with` of `replace`, `insert`, and `create`.
A value of several lines uses a block: `NAME {`, the value lines with the
indent of `NAME` plus two spaces, and `}`. In a block, `tx` removes that
indent and keeps the rest as raw text, so a brace in the text is an
ordinary character. A value has no quotes and
no escapes. Each field appears at most one time, in a fixed order. A
statement cannot contain a statement. The `to` field of `move` is a block
that holds fields.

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
- An agent that writes a wrong layout gets an error with the repair.
- Teaching cost is real today. The notation is longer than a flag where no
  read turn goes away, and the evidence does not yet show a net gain.
- The bet can fail. No agent trial measured the notation before adoption.
  A later measurement can show no gain. A later decision then settles the
  future of the notation.
- `exec` is the only edit interface, for agents, people, and scripts.
- Three conveniences left the CLI with the removed commands and
  `tx batch`. A `sub` statement always needs `expect { N }`. A `replace`
  statement aligns its text to the indent of the first target line, or
  refuses. An `insert` next to a target adds the indent of the first target
  line when the first new line has none; else it adds text as written. A
  writer who gives an indent is trusted, because an insert often sits after
  an opener. In a file indented with tabs, both drop spaces that every new
  line starts with, a slip into the block margin (2026-12-14: 112 first
  programs of the Haiku XL run were refused for it; an offline replay of
  that run accepts 72 more first programs, with no regression).
  A numbered span never moves to a nearby line.
- A `where` that several lines contain takes the one line whose whole
  text it is, apart from spaces at its edges; the reply has a note. The
  writer copied that line. With two such lines, or none, `tx` refuses
  (2026-12-14: 144 first programs of the Haiku XL run were refused for
  a `where` with several lines; an offline replay takes the line the
  agent meant in 30 of them: 26 gains and 3 equal to the agent's own
  fix. The 30th result differs only in the indent of the agent's text).
- A `with` value line of `replace`, `create` or `insert` that lacks the
  margin reads as text as written when no value line has the margin and
  tabs or column 0 start it; the reply has a note. It is the same
  program as one with the margin written out. The other fields and a
  block with some margined lines keep the error: the lines may count
  from the file or from the block. An `insert` keeps the depth that the
  writer gave, so `tx` stages raw tab lines only when the first one has
  the tabs of the line next to the place, or one more after a line that
  opens a block. A first line at column 0 or with spaces keeps the error:
  column 0 may be what the writer meant (2026-12-14: 141
  first programs of the Haiku XL run were refused for a short value
  line; an offline replay accepts 28: 23 gains and 5 equal to the
  agent's own fix, with no misread and no regression in 720 programs
  that passed before. A first version also took `insert` and lines
  beside margined ones: it accepted 98 but regressed 3 programs, so it
  was narrowed twice. The depth check then opened 114 refused first
  programs to this rule: 23 accepted, 19 gains, 2 partial, 1 equal to
  the agent's own fix and 1 that copies the agent's own wrong text.
  A version that also aligned column-0 lines regressed 2 programs that
  wrote column 0 on purpose, so it was dropped. 7 of 8 blocks that were
  one tab off stay refused. 800 first programs that passed before still
  pass).
- The lines of a statement after its header may share an extra indent
  (fields on four spaces, the closer on none or two). `tx` drops it only
  when each block value starts two spaces past its field, or when the
  value is the `with` of a `replace`, and refuses otherwise: a value two
  levels deep may mean leading spaces. A `replace` aligns its first new
  line to the target, so both readings give the same new lines
  (2026-12-14: 115 first programs of the Haiku XL run were refused for
  layout; an offline replay of them accepts 33 more, none misread by this
  rule. The 77 left mostly give block values two levels deep).
- A field on one line, as in `where { x }`, may have any indent: it holds
  no text before its name, and the parser reads the same program either
  way (2026-12-14: with the `replace` reading above, 81 first programs
  of the Haiku XL run that were still refused for layout give 35 gains
  and 2 programs equal to the agent's own fix in an offline replay of
  all 10,097 first programs. First try goes from 9,100 to 9,135. Three
  become misreads, each in another rule: an insert whose value starts
  two levels deep, and two `replace` values whose own lines mix
  indents. The 8,405 first programs that passed before still pass).
- New lines of an `insert` that sit two or six spaces deeper than the line
  above the place move two spaces left, when the file indents by four
  spaces, every indent is a multiple of four, and every new line has
  those two spaces. The writer put the
  block value four spaces past `with`, not two, so each line kept two
  spaces too many. `replace` already aligns to its target, so only
  `insert` needs the rule. The rule leaves a line that is two deeper
  after a line that ends with `{`, `(`, `[` or `:`, because a step of two
  may be meant. It leaves a line that is two deeper after a list item
  that starts with `- `, because two spaces line up with the item text.
  It leaves a file with another indent, such as 6 or 10 spaces, where
  two spaces
  are a normal step, and a block with a line that has less than two
  spaces. Lines of a block comment that start with `*` do not set the
  indent. The reply has a note (2026-12-14: 242 tasks of the Haiku XL run
  were accepted with a wrong result; 66 had the right text at the wrong
  indent. In the 3,788 first programs replayed, the rule touches 101:
  100 end nearer to the intended file than before and 75 equal it. One
  ends further off, because the agent mixed steps of 2 and 4 in its own
  text. Three misread tasks become gains and one becomes partial. 800
  first programs that passed before still pass. The rule does not reach
  a file indented by two. There, 293 of 350 inserts with this shape had
  the slip and 57 did not, so the rule cannot tell them apart).
- A one-line text field with a slip in its braces is read when it has one
  reading, and the reply has a note: no closing ` }` before a field or a
  `}`, no space before the closing `}`, or a value that ends with `{` and
  a space. `tx` refuses every other slip, because a `}` or a trailing
  space can be text (2026-12-14: 292 first programs of the Haiku XL run
  were refused for it; an offline replay of them accepts 226 more: 206
  gains, 14 equal to the agent's own fix, and 6 partial. 12 are misread,
  each by text or indent that the agent wrote, none by the reading of
  the braces. The 54 left mostly have a trailing space that is not after a
  `{`, a value that goes on in the next line, or a `}` that closes the
  statement).
- In `insert` and `create`, a block whose closing `}` has the margin of its
  value lines, right before the `}` of the statement, ends there. The
  writer who slips so also indents the value lines two spaces too far,
  so `tx` takes two spaces from each. It does this only when the other
  value lines have balanced braces, so that the line cannot be text,
  and each starts with the deeper margin; else the error stays. A
  `replace` keeps the error: a `}` at the end of its text can close a
  block of the file, and a first version that took it too misread
  nushell-fcd415d4ea. The reply has a note (2026-12-14: 59 first
  programs of the Haiku XL run were refused for a block with no
  closing `}`; an offline replay accepts 23 of them: 21 gains and 2
  misread by the indent of the agent's text. A first version that only
  moved the `}` left 19 misread, because the value lines are two spaces
  too deep; the deeper margin matched the agent's meaning in 12 of 12
  programs where the two readings differed. The 36 left give no
  closer, a `}` that the value needs, or a `}` at another indent. No
  regression in 800 programs that passed before).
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
- Fields of the wrong shape are read when they have one reading, and the
  reply has a note. An `insert` that has a `target` and a `place` for
  the same position keeps the `place`. A `target` that holds a
  `where` is `target { line }` and that `where`. A `where` with no
  `target` in `replace`, `delete`, `move` or `sub` means
  `target { line }`. Several `file` fields at the start are one
  `file` field. `tx` refuses an `insert` whose `target` differs from
  its `place`, such as `after last line`
  (2026-12-14: 84 first programs of the Haiku XL run had fields of the
  wrong shape; an offline replay accepts 69: 59 gains, 4 equal to the
  agent's own fix, 1 partial and 5 misread, each by text or indent
  that the agent wrote or by another rule, none by this one. By kind:
  22 of 31 inserts, 17 of 20 targets that hold a `where`, 15 of 18
  where-only statements and 15 of 15 repeated `file` fields. The 9
  inserts left name a `target` that differs from the `place`. No
  regression in 800 programs that passed before).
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
7. Flat. A statement is one brace group, and statements do not nest.
8. Words for operations. Symbols only delimit statements and text.
9. Raw text. Text has no escape sequences. A one-line value may hold
   braces, paired or not. An empty value is `NAME { }`. A value that
   starts with a field name, or ends with white space, goes in a block.
10. Useful rejection. An error gives the line, the problem, and the text
    to write.

The round-trip check enforces rules 2, 3, 4, and 7.

## Choices and their alternatives

Each row is one choice of version 0 and the alternative that lost.
No agent trial compared them. Change a row only with new evidence.

| Choice | Alternative |
| --- | --- |
| A brace group with one field on each line | One statement line with text lines below it |
| A value in braces, one line or a block | Text that runs raw to the line end |
| A one-line value with any braces, and `NAME { }` for an empty value, and a block only for a leading field name or white space at the end | Escapes for a brace in a one-line value, a ban on every brace in a one-line value, and a block for braces that do not pair |
| One name for a field with many lines | A name on each text line |
| Several paths in one `file` field | A separate statement for each file |
| `all lines` as a necessary scope line | No scope line for a full file |
| One empty line between statements | No empty lines |
| Exactly two spaces before each line | Free indentation |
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

[research]: https://github.com/janbjorge/tx/blob/main/research/AGENT_NOTATIONS.md
[model]: https://github.com/janbjorge/tx/blob/main/research/TURN_MODEL_2026-12-10.md
[corpus]: https://github.com/janbjorge/tx/blob/main/research/TASK_CORPUS_2026-12-10.md
[scan]: https://github.com/janbjorge/tx/blob/main/research/BYPASS_SCAN_2026-12-10.md
[guard]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-11-guard/trial/summary.md
[notation]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-single-shot-notation/REPORT.md
[loop]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-single-shot-loop/REPORT.md
[agent]: https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-agent-after-fixes/REPORT.md
