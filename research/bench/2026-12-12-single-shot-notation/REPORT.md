# Single-shot test of three notations

Date: 2026-12-12. This note compares three notations for the text fields
of `tx exec`. The model writes one program for each task, in one shot and
with no tools. The note follows
[the brace collision note](../2026-12-12-brace-collision/REPORT.md), which
names the problem and lists the fixes. It gives findings and makes no
decision. The tx parser did not change. Tags: **[R]** measured in this run
or read in the source, **[U]** not verified, **[I]** inference.

The first version of this note gave 26/42 correct programs for B and 32/42
for C. Those counts were wrong. The converter of this test changed a value
line of spaces into an empty line, and tx refuses that line. The section
"Audit" gives the fault and the checks. The numbers here are from the
score after the correction.

The section "Follow-up: arm N" is later than the test. It gives one more
arm, on the parser without the brace guard.

## The arms

- **A**: today's rules, as in `tx exec --help` of build 5497392.
- **B**: a block for every text field. `where`, `first`, `last`, `from`,
  `until`, `find` and `with` always take a block. `file`, `target`,
  `place` and `expect` stay on one line. A text field on one line is an
  error. This is option 2 of the brace collision note.
- **C**: the one-line form for any single line. tx reads the text between
  `NAME { ` and the last ` }` of the line. It does not count braces, and
  it does not check the end of the text. Several lines take a block. A
  block of one line is an error. This is option 3 of the brace collision
  note.

Arm C needs a rule for empty texts and for texts of spaces only. This
test uses the same reading for them: the empty text is `NAME {  }`, with
two spaces between the braces. The spaces of a text of spaces only go
between `NAME { ` and ` }`. `NAME { }` with one space is an error.

Option 1 of the brace collision note, braces in anchors only, is not an
arm of this test.

## Findings

- **[R]** Correct programs: A 20/42 (47.6%), B 23/42 (54.8%), C 29/42
  (69.0%).
- **[R]** Valid programs: A 26/42 (61.9%), B 27/42 (64.3%), C 36/42
  (85.7%). Accepted programs: A 23/42 (54.8%), B 25/42 (59.5%), C 32/42
  (76.2%).
- **[R]** tx refused 16 of the 42 A programs (38.1%) for a brace
  collision. Older data on the same tasks agree: 8 of 18 programs (44.4%)
  in the single-shot run of 2026-12-11, and 17 of 42 first programs
  (40.5%) in the baseline agent runs.
- **[R]** 12 of those 16 A programs give the correct files when a script
  reads each text as the model wrote it. With that reading, A has 32/42
  (76.2%) correct programs.
- **[R]** No B program and no C program broke the form rule of its arm.
  **[I]** For C this says little, because C has no form rule for a text
  of one line. The evidence for C is the reading of the A programs above.
- **[R]** B and C have layout errors that A does not have: 9 B programs
  and 5 C programs. 12 of the 14 hold an empty value line that the model
  filled with the 4 spaces of the block. No A program holds such a line.
- **[R]** 6 B programs and 1 C program put a target in `place`. No A
  program does.
- **[R]** C has more correct programs than A on 10 tasks and fewer on 2
  tasks (sign test, two-sided p = 0.039). B against A gives 7 and 4
  (p = 0.549). C against B gives 8 and 2 (p = 0.109).
- **[R]** Accepted programs with wrong files: A 3/23 (13.0%), B 2/25
  (8.0%), C 3/32 (9.4%).
- **[R]** The B programs have 24.0% more lines and 1.0% more characters
  than the A programs. One call cost 0.0296 USD in A, 0.0273 USD in B and
  0.0282 USD in C.
- **[I]** The test measures the first program of the model. It does not
  measure a retry after a refusal, and it does not measure an agent that
  reads files.

## Method

### References

Each arm has one reference: `specs/A.md`, `specs/B.md` and `specs/C.md`.
`shot.py specs` builds them from the output of `tx exec --help`. Each
reference holds the rules of a program, the rules of a field, the
templates, the field table and the two examples of the help. Only the
rules of a field differ between the arms. The B reference also shows each
text field of a template as a block. The examples are the same two
programs in the form of the arm, without the shell lines.

| arm | characters | words | lines |
|---|---|---|---|
| A | 4863 | 915 | 150 |
| B | 4809 | 874 | 175 |
| C | 4836 | 916 | 148 |

Each reference differs from the help in two places:

- It adds the sentence "An empty line of the text is an empty line of the
  block." The A and B references also add "An empty text is a block of
  one empty line." Thus each arm says how to write an empty text.
- It ends with seven lines for this test. They say that each file is at
  version v1, that `PATH@v1` goes only with `lines N..N`, and that the
  program starts at column 1. The single-shot run of 2026-12-11 used the
  same sentences.

### Tasks

The pool is the 42 tasks of the baseline. 24 of them change one or more
lines that hold `{` or `}`. 3 of the 24 add a file, and tx cannot create
a file. The other 21 are the tasks of this test. `tasks.json` lists the
pool with the counts.

### Prompt and model

A prompt is the reference of the arm and one task. The task part holds
the commit message, the change as a unified diff, and the changed spans
of the before files with 4 lines of context, in the format of `tx peek`.
The model must reply with one program in one fenced block. `prompts/`
holds the 63 prompts.

- Model: claude-sonnet-5-5, from `claude -p --model sonnet` of Claude
  Code 2.1.341. Sonnet is the default of `bench/run.py`.
- Flags: `--safe-mode --strict-mcp-config --tools ""
  --disable-slash-commands --no-session-persistence`. The model has no
  tools. `call` in `shot.py` has the full command.
- Each prompt ran 2 times, as 2 independent calls: 126 calls.
- **[R]** No call shows a leak marker, a tool, a skill or an MCP server.

### Score

`shot.py score` asks three questions for each program.

1. **Valid**: does the program follow the notation of its arm? For A, tx
   reads the program as the model wrote it: `tx exec` does not exit with
   code 3. For B and C, the checker (`parse` in `shot.py`) applies the
   form rule of the arm. A converter (`render`) then writes the program
   in today's form, and tx reads that program.
2. **Accepted**: does `tx exec` stage the program, in today's form, on a
   copy of the `before/` files of the task?
3. **Correct**: after `tx commit`, are the files equal to the `after/`
   files of the task, byte for byte?

The converter changes only the form of a text field: one line to a
block, or a block to one line. It keeps each other line as the model
wrote it. Thus tx checks the layout, the field order and the word fields
of each arm in the same way. The checker refuses what tx refuses in a
block: a value line with too little indent, and an empty value line that
holds spaces. The build is tx 0.4.0 at 5497392.

`shot.py selftest` checks the checker and the converter. It writes 14
hard texts in B and in C, such as `}`, `if (x) {`, `a }`, an empty text
and a text of one space. Each text reaches a file through tx with no
change. tx also stages the examples of each reference, and tx refuses the
value line of spaces that the checker refuses.

The score has a second reading, the free reading. It takes a text field
in the one-line form or in a block, with no form rule. It keeps each
layout rule. It shows the edit behind a refusal for form. For each B
program and each C program, the free reading gives the same result as
the strict score.

The class of a refused program is the class of its first error line, as
in `split.py` of the brace collision note. This note adds the class
`place` for a target in `place`. The brace collision note counted that
mistake as a collision.

## Audit

`audit.py` checks the run again from `out/runs.jsonl` and
`out/scores.jsonl`. `out/audit.txt` holds its output.

**[R]** The audit found one fault. In a block, tx refuses an empty value
line that holds the 4 spaces of the block: "the layout is not canonical".
The converter wrote that line as an empty line, so tx did not see it. 12
programs hold such a line: 8 in B, 4 in C and 0 in A. Before the
correction, 6 of the 12 had the result correct (3 in B, 3 in C), 1 had
wrong files, and tx refused 5 for an empty `last`. The checker now
refuses the line, and the 12 programs count as layout errors.

**[R]** The other checks found no fault:

- Labels: each of the 126 rows has the prompt size of its arm and of no
  other arm. Each task has the same task text in the 3 arms.
- Reference A: only the lines that "References" names are not lines of
  the help.
- Samples: the 2 programs of a task are the same text in 1 task of A, 3
  of B and 3 of C. The others differ.
- Arm A: tx got each of the 42 programs as the model wrote it. For the
  26 programs that tx parsed, the reader and the converter give back the
  same text.
- Round trip: for each B and C program that the checker took, the
  canonical print in the form of the arm is the program. Thus the
  converter changes nothing but the form of a text field.
- 13 C programs are also programs of today's notation. tx gives each of
  them the result of the score with no converter.
- Each program ran again with `diff -r` in place of the compare of the
  scorer: 113 programs, and no result differs.

## Results

| arm | programs | valid | accepted | correct |
|---|---|---|---|---|
| A | 42 | 26 (61.9%) | 23 (54.8%) | 20 (47.6%) |
| B | 42 | 27 (64.3%) | 25 (59.5%) | 23 (54.8%) |
| C | 42 | 36 (85.7%) | 32 (76.2%) | 29 (69.0%) |

With the free reading, A has 37/42 (88.1%) accepted programs and 32/42
(76.2%) correct programs. B and C do not change.

Each program has one result:

| result | A | B | C |
|---|---|---|---|
| correct | 20 (47.6%) | 23 (54.8%) | 29 (69.0%) |
| accepted, wrong files | 3 (7.1%) | 2 (4.8%) | 3 (7.1%) |
| refused: form of a text (brace collision) | 16 (38.1%) | 0 | 0 |
| refused: layout | 0 | 9 (21.4%) | 5 (11.9%) |
| refused: a target in `place` | 0 | 6 (14.3%) | 1 (2.4%) |
| refused: addressing | 3 (7.1%) | 2 (4.8%) | 4 (9.5%) |

The errors by class. "checker" is the checker of this test, and "tx" is
the first error line of `tx exec`:

| arm | found by | exit | class | programs |
|---|---|---|---|---|
| A | tx | 3 | the value of `where` has braces that do not match | 5 |
| A | tx | 3 | the value of `first` has braces that do not match | 4 |
| A | tx | 3 | the value of `last` has braces that do not match | 2 |
| A | tx | 3 | the value of `with` has braces that do not match | 2 |
| A | tx | 3 | the value of `from` has braces that do not match | 1 |
| A | tx | 3 | the value of `where` ends with " }" | 1 |
| A | tx | 3 | a value of one line has no block | 1 |
| A | tx | 2 | `where` locates 2 lines | 2 |
| A | tx | 2 | `last` is not in the line | 1 |
| A | tx | 0 | wrong files: indent only | 2 |
| A | tx | 0 | wrong files: other | 1 |
| B | checker | - | an empty value line that holds spaces | 8 |
| B | checker | - | a value line with too little indent | 1 |
| B | tx | 3 | the value of `place` ends with " }" | 5 |
| B | tx | 3 | the value of `place` has braces that do not match | 1 |
| B | tx | 2 | `where` locates 2 lines | 2 |
| B | tx | 0 | wrong files: indent only | 2 |
| C | checker | - | an empty value line that holds spaces | 4 |
| C | tx | 3 | the text of `last` is empty | 1 |
| C | tx | 3 | the value of `place` ends with " }" | 1 |
| C | tx | 2 | `where` locates 2 lines | 4 |
| C | tx | 0 | wrong files: indent only | 1 |
| C | tx | 0 | wrong files: other | 2 |

### Arm A: brace collision

**[R]** All 16 collisions are parse errors (exit code 3). 13 are in an
anchor field and 3 are in `with`. 14 are a brace mismatch: the model put
a text with an open brace on one line. Three lines from the programs:

```
first { if (gd->flags & GRID_HISTORY) { }
where { export class Empty extends List { } }
with { if (includeServiceMetadata && !inetAddressesOnly) { }
```

**[R]** One collision goes the other way. tinygrad-22ffff3258 has a
`with` block of one line that fits the one-line form.

**[R]** The free reading of the 16 programs gives 12 correct programs, 2
programs with a wrong indent, and 2 programs with a `where` that locates
2 lines.

**[R]** tx refused 3 A programs for a different cause than form, against
17 B programs and 10 C programs. **[I]** tx reports parse errors first,
so a collision can hide a second error. The free reading shows 4 such
programs in A.

### Arm B

**[R]** No B program has a text field on one line. The 15 refusals that
A does not have are these:

- 8 programs hold an empty value line with the 4 spaces of the block. In
  5 of them, that line is the only line of a `last` block: the span of
  the model ends at an empty line of the file. In the other 3, the lines
  are empty lines of a `with` block.
- 6 programs write a target in `place`, as in
  `place { before target { line } }`. The correct form is
  `place { before line }`. `place` is a word field, so the three arms
  have the same rule for it.
- 1 program starts the lines of a `with` block with a tab and does not
  write the 4 spaces of the block.

**[I]** The cause of the two large classes is not known. This test has
one wording of each reference, so it cannot tell the notation from the
wording.

### Arm C

- **[R]** No C program has a block of one line, and none has `NAME { }`.
- **[R]** The C programs hold 406 one-line text fields. 59 of them, in 28
  of the 42 programs, hold a text that today's rule refuses on one line.
- **[R]** 4 programs hold an empty value line with the 4 spaces of the
  block, each time in a `with` block.
- **[R]** 3 one-line texts are empty or hold only spaces. One is
  `last {  }` for a span that ends at an empty line of the file. tx
  refuses an empty anchor.
- **[R]** One program writes all fields of a place on one line:
  `place { after target { lines 314..314 } first { } } last { } } }`.
  tx refuses it.
- **[I]** C has 3 fewer correct programs than the free reading of A (29
  against 32). The C programs make layout errors that the A programs do
  not make, so the free reading of A is the better estimate of the
  refusals that the brace check causes.

### Errors in every arm

**[R]** 9 programs have an addressing error, and 8 of these have a
`where` that locates 2 lines. The model gets only the changed spans, so
it cannot see the second line. tinygrad-22ffff3258 has no correct program
in its 6 programs.

**[R]** 8 accepted programs give wrong files: 5 differ only in the
indent, and 3 differ in other lines. Each arm has this result, and the
free reading of A adds 2 (5/37, 13.5%).

**[R]** 4 tasks have a correct program in all 6 programs:
fastapi-f75181e4ad, ghostty-241a7bca3b, gleam-b856a305b4 and
tmux-853977c7b6.

### Tasks

A task counts when each of its 2 programs is correct:

| arm | tasks |
|---|---|
| A | 6/21 (28.6%) |
| B | 7/21 (33.3%) |
| C | 11/21 (52.4%) |

The comparison by task uses the number of correct programs of the 2:

| arms | first arm has more | equal | fewer | sign test, two-sided p |
|---|---|---|---|---|
| B against A | 7 | 10 | 4 | 0.549 |
| C against A | 10 | 9 | 2 | 0.039 |
| C against B | 8 | 11 | 2 | 0.109 |

`out/tables.md` has the count for each task.

### Tokens and cost

| arm | calls | input tokens | output tokens | output tokens per call | program lines | program characters | cost USD | USD per call |
|---|---|---|---|---|---|---|---|---|
| A | 42 | 308856 | 78480 | 1869 | 2595 | 73830 | 1.2421 | 0.0296 |
| B | 42 | 308184 | 69161 | 1647 | 3219 | 74574 | 1.1475 | 0.0273 |
| C | 42 | 308730 | 72815 | 1734 | 2570 | 74289 | 1.1852 | 0.0282 |
| all | 126 | 925770 | 220456 | 1750 | 8384 | 222693 | 3.5748 | 0.0284 |

- **[R]** The input tokens are 252 plain, 327474 written to the cache and
  598044 read from the cache. The first sample cost 2.4152 USD and the
  second sample cost 1.1596 USD.
- **[R]** The estimate before the run was 3.45 USD. The run cost 3.5748
  USD, 3.6% more.
- **[R]** Against A, the B programs have 24.0% more lines and 1.0% more
  characters. The C programs have 1.0% fewer lines and 0.6% more
  characters.
- **[R]** Against A, B has 11.9% fewer output tokens and C has 7.2%
  fewer.
- **[I]** An A program has 1758 characters on average, and an A call has
  1869 output tokens. Thus the output tokens are not only program text,
  and the token difference between the arms does not come from the
  length of the programs.

## Limits

- **[R]** Each arm has 42 programs from 21 tasks, 2 samples and one
  model. Only the difference between C and A has a sign test p below
  0.05.
- **[R]** The model gets the diff of the change. It writes down an edit
  that it does not have to design.
- **[I]** A refusal is not a failure in an agent run. In the baseline,
  the agents got 79 of 84 task runs correct after 162 refusals. This
  test counts only the first program, so it gives the refusals and not
  the cost of a retry.
- **[R]** B and C are not in tx. The checker and the converter are a
  script, and tx has no error message for the form rules of B and C.
- **[R]** The scorer had two faults, and both are corrected. The first
  ended a fenced block at an indented fence line in a program, and it cut
  the 6 programs of fastapi-f75181e4ad. The second is the value line of
  spaces in "Audit". No call ran again.
- **[I]** Each arm has one reference. A different wording of a reference
  can change the classes that are not about the form of a text, such as
  the target in `place` and the value line of spaces.

## Follow-up: arm N, the parser without the brace guard

After this test, the owner removed the brace guard from the parser
(ADR-0011, revised 2026-12-12). A one-line value keeps every brace. A
block that holds one line with braces is now an error. Arm N tests that
parser with its own help text. It has the tasks, the task text, the model
and the call of arm A, with 2 samples for each task. `arm_n.py` makes the
reference from the new `tx exec --help` in the same way as for arm A. The
references of A and N differ in 8 removed lines and 6 added lines. tx gets
each program as the model wrote it. The control is the recorded arm A. No
arm A call ran again.

| arm | valid | accepted | correct |
| --- | --- | --- | --- |
| A, old parser | 26/42 (61.9%) | 23/42 (54.8%) | 20/42 (47.6%) |
| N, new parser | 36/42 (85.7%) | 30/42 (71.4%) | 26/42 (61.9%) |

- **[R]** Refusals for the form of a value: A 16/42, N 1/42. By task, N
  has fewer in 12 tasks and more in 0 (sign test, p = 0.0005).
- **[R]** The model follows the new help. The N programs hold 401
  one-line text fields. 71 of them, in 27 programs, are texts that the
  old rule refuses. One program holds a block of one line, and tx refuses
  it.
- **[R]** tx reads more programs. By task, N has more valid programs in
  11 tasks and fewer in 2 (p = 0.0225).
- **[R]** The gain in correct programs is not proven. N has 6 more correct
  programs. By task, N has more in 8 tasks and fewer in 4 (p = 0.388).
  Accepted programs: more in 9 tasks, fewer in 4 (p = 0.267).
- **[R]** Other results went up in N. Layout refusals: A 0, N 5. Programs
  with exit code 2 or with wrong files: A 6, N 10. Neither difference is
  significant (p = 0.250 and p = 0.375). The 5 layout refusals are 2
  programs with too little indent in `with`, 2 with an empty value line
  that holds spaces, and 1 with a target in `place`.
- **[R]** Accepted programs with wrong files: A 3/23 (13.0%), N 4/30
  (13.3%). 3 of the 4 in N differ in indent only.
- **[R]** Arm N is below the free reading of arm A (32/42 correct) and
  below arm C (29/42). N against C by task: more in 3 tasks, fewer in 6
  (p = 0.508).
- **[I]** The brace refusals are gone. With 2 samples for each task, this
  test cannot show how many more first programs are correct.
- **[R]** Arm N: 42 calls, 1.2066 USD, 72577 output tokens, model
  claude-sonnet-5-5, 0 leak markers, 42 replies with a program.

The scores of arms A, B and C need the parser of build 5497392. With the
new parser, `shot.py score` gives other numbers for those arms.

## Data

- `shot.py`: the checker, the converter, the references, the model call,
  the scorer and the tables.
- `audit.py`: the checks of "Audit". `out/audit.txt`: its output.
- `tasks.json`: the 42 pool tasks, with the 21 that this test uses.
- `specs/`: the reference of each arm. `prompts/`: the 63 prompts.
- `out/runs.jsonl`: the 126 replies, with the token counts and the cost.
- `out/scores.jsonl`: each program, its form in today's notation, and
  the strict and free results with the output of tx.
- `out/tables.md`: the tables behind this note.
- `arm_n.py`: arm N. `specs/N.md`, `prompts/*.N.txt`, `out/runs-n.jsonl`,
  `out/scores-n.jsonl` and `out/tables-n.md`: its reference, prompts,
  replies, scores and tables.

## Reproduce

Run from this directory. `tasks` and `specs` need `bench/corpus/tasks`,
which is not in git. `specs`, `score`, `selftest` and `audit.py` need a
release build of tx at `target/release/tx`, or `--tx <path>` for
`shot.py`. `estimate` reads the runs of `2026-12-11-guard/single-shot/`.

```sh
python3 -I shot.py selftest
python3 -I shot.py tasks
python3 -I shot.py specs
python3 -I shot.py estimate
python3 -I shot.py run --samples 2 --budget 4.85
python3 -I shot.py score
python3 -I shot.py report
python3 -I audit.py
```

`run` is the paid step. It skips each call that `out/runs.jsonl` already
holds, and it starts no new call when the total cost reaches the budget.

Arm N needs the new parser at `target/release/tx`:

```sh
python3 -I arm_n.py specs
python3 -I arm_n.py run --budget 1.80
python3 -I arm_n.py score
python3 -I arm_n.py report
```
