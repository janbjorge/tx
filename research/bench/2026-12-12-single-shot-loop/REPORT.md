# Single-shot loop baseline

Date: 2026-12-12. This note gives the first program of the model for 186
corpus tasks. tx has the parser of the working tree: commit 5497392 plus
the change that removes the brace guard (ADR-0011, revised 2026-12-12).
The note ranks the error classes that are left. It gives findings and
makes no decision. Tags: **[R]** measured in this run or read in the
source, **[U]** not verified, **[I]** inference.

## Method

The method is that of arm N in
[the single-shot notation note](../2026-12-12-single-shot-notation/REPORT.md).
The model gets the reference of arm N and one task: the commit message,
the diff, and the windows of the files before the change. It has no
tools, and it writes one program. tx gets the program as written, on a
copy of `before/`. A program is correct when the files after `tx commit`
equal `after/`.

- Tasks: the 186 corpus tasks that add no file. The other 22 tasks add a
  file, and tx has no verb for that.
- Samples: 3 for each task, 558 calls, 6 at a time. A pilot of 6 calls
  ran first, and its rows are part of the 558.
- Model: claude-sonnet-5-5 in each call. No call has a leak marker, and
  each reply has a program. 23 replies have more than one fenced block,
  and the scorer takes the last one.
- Cost: 8.3498 USD, 0.0150 USD for each call.

## Findings

- **[R]** 407 of 558 programs are correct (72.9%). tx reads 456 (81.7%)
  and accepts 433 (77.6%).
- **[R]** 111 of 186 tasks have 3 correct programs of 3 (59.7%). 30 tasks
  have 0 of 3 (16.1%).
- **[R]** The largest class is a blank value line that holds spaces. tx
  refuses 65 programs (11.6%) in 36 tasks with "the layout is not
  canonical" and the label "remove the spaces from this empty line". The
  65 programs hold 169 such lines, and each line is exactly 4 spaces, the
  indent of the block. With the spaces removed, 59 of the 65 programs are
  correct, 3 fail on a selection and 3 give wrong files.
- **[R]** The reference of the test says "An empty line of the text is an
  empty line of the block." The text of `tx exec --help` does not have
  that sentence.
- **[R]** Accepted programs with wrong files: 26 of 433 (6.0%). 22 differ
  in the indent only. 24 of the 26 hold an `insert` statement.
- **[R]** Programs with an `insert` statement: 171 of 301 are correct
  (56.8%). Programs without one: 236 of 257 (91.8%).
- **[R]** A `where` or an `until` that locates several lines or no line:
  22 programs in 9 tasks.
- **[R]** A block of one line that fits the one-line form: 12 programs in
  10 tasks. In 6 of the 12, the text starts with a space or a tab.
- **[R]** A target written inside `place`: 7 programs in 7 tasks.
- **[R]** By edit shape, correct programs: delete 12/12, replace 58/60,
  inside-line 71/78, mixed 214/309, insert 52/99.
- **[R]** Tasks with a brace in a changed line: 179/270 correct (66.3%).
  Tasks without one: 228/288 (79.2%).
- **[R]** The model wrote 269 one-line texts that the old brace rule
  refuses, in 129 programs.
- **[R]** The 21 tasks of arm N give 39/63 correct here (61.9%). Arm N
  gave 26/42 (61.9%).

## Error classes

| exit | class | programs | tasks |
| --- | --- | --- | --- |
| 3 | layout: a blank value line that holds spaces | 65 | 36 |
| 0 | wrong files: indent | 22 | 16 |
| 2 | `where` or `until` locates several lines | 19 | 8 |
| 3 | form: a value of one line has no block | 12 | 10 |
| 3 | layout: a target inside `place` | 7 | 7 |
| 2 | `until` locates no line | 3 | 1 |
| 3 | layout: a value line with too little indent | 3 | 3 |
| 3 | layout: the text of `first` is empty | 3 | 2 |
| 3 | a path with a space in `file` | 3 | 1 |
| 3 | form: a bad value in braces | 4 | 4 |
| 0 | wrong files: other | 4 | 3 |
| 3, 2 | other, one program each | 6 | 6 |

`out/tables.md` has the full table and the results by repo, by edit
shape and by the number of files.

## Follow-up: a blank line of spaces is an empty line

Later on the same day, the parser got one change in
`crates/tx-lang/src/parse.rs`: tx reads a value line of only spaces,
not longer than the indent of its block, as an empty line. The text of
`tx exec --help` did not change, so the 558 replies stay valid.
`rescore.py` gives each recorded program to the new tx. No model call
ran.

- **[R]** 466 of 558 programs are correct (83.5%). Before the change:
  407 (72.9%). tx reads 521 (93.4%) and accepts 495 (88.7%).
- **[R]** 65 programs have a different result. They are the 65 programs
  of the largest class: 59 are correct now, 3 fail on a selection and 3
  give wrong files. No program that was correct is wrong now.
- **[R]** By task: 32 tasks have more correct programs, 154 have the
  same number and 0 have fewer (sign test, p = 4.7e-10).
- **[R]** 138 of 186 tasks have 3 correct programs of 3 (74.2%). 16
  tasks have 0 of 3 (8.6%).
- **[R]** Programs with an `insert` statement: 230 of 301 are correct
  (76.4%). Programs without one: 236 of 257 (91.8%), as before.
- **[R]** Accepted programs with wrong files: 29 of 495 (5.9%). 24
  differ in the indent only.
- **[R]** The largest classes that are left: wrong files by indent, 24
  programs in 17 tasks; a `where` or an `until` that locates several
  lines, 21 in 8; a block of one line that fits the one-line form, 12 in
  10; a target inside `place`, 7 in 7.
- **[I]** The numbers are those of the same 558 replies on a new parser.
  A new run of the model can give different numbers.

## Limits

- **[R]** The test has one shot and no retry. A refusal costs a turn in an
  agent run, not the task.
- **[R]** The model gets the diff. It does not design the edit.
- **[R]** One model, one reference, 3 samples for each task.
- **[I]** A window shows only the lines near the change. The model cannot
  see a second line that a `where` text matches.

## Data

- `loop.py`: the task list, the model call, the scorer and the tables. It
  uses `shot.py` and `arm_n.py` of the single-shot notation note.
- `tasks.json`: the 186 tasks. `prompts/`: the 186 prompts.
- `out/runs.jsonl`: the 558 replies, with the token counts and the cost.
- `out/scores.jsonl`: each program with the output of tx.
- `out/tables.md`: the tables behind this note.
- `rescore.py`: the scorer of the follow-up. It makes no model call.
- `out/scores-blank-fix.jsonl`: each program with the output of the tx
  that has the blank line change.

## Reproduce

Run from this directory. Needs `bench/corpus/tasks`, which is not in git,
and a release build of tx at `target/release/tx`.

```sh
python3 -I loop.py tasks
python3 -I loop.py run --budget 20
python3 -I loop.py score
python3 -I loop.py report
python3 -I rescore.py blank-fix
```

`run` is the paid step. It skips each call that `out/runs.jsonl` already
holds.
