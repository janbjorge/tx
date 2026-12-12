# Agent runs after the brace and blank line changes

Date: 2026-12-12. This note gives the mode A agent runs on commit 1994380.
That commit has two parser changes that the baseline does not have:
d8f27df (tx does not count braces in a one-line text) and bc6354a (a blank
value line of spaces is an empty line). The note gives findings and makes
no decision. Tags: **[R]** measured in this run or read in the source,
**[U]** not verified, **[I]** inference.

## Method

The method is that of [the baseline](../2026-12-12-baseline/REPORT.md):
the same 42 tasks, 2 runs each, `bench/run.py` in mode A, model
claude-sonnet-5-5, `--permission-mode auto`, 4 jobs. The agent gets the
diff of a corpus task and makes it with the tx CLI.

- Build: `run.py` built tx from the repository at 1994380. The working
  tree was equal to that commit. The baseline used an export of ea1750f.
- **[R]** Between ea1750f and 1994380, `git log` shows four commits that
  change `crates`, `bench/run.py` or `docs/exec.md`: the two parser
  changes, d8f4646 (the count of refusals) and 9fde5cb (the cursor
  runner). The baseline rows are those that `run.py rescore` wrote with
  d8f4646.
- A pilot of 1 task ran first. Its row is in `pilot/` and is not part of
  the 84 rows.
- Cost: 5.2299 USD with the pilot.

## Findings

| measure | baseline ea1750f | after 1994380 |
| --- | --- | --- |
| final pass | 79/84 (94.0%) | 74/84 (88.1%) |
| first-try pass | 24/84 (28.6%) | 36/84 (42.9%) |
| pass with no refusal | 22/84 (26.2%) | 31/84 (36.9%) |
| refused exec calls | 162/285 (56.8%) | 99/216 (45.8%) |
| exec calls | 285 | 216 |
| tool calls | 518 | 458 |
| denied calls | 14 | 22 |
| turns | 602 | 542 |
| cost per task run, USD | 0.073 | 0.062 |
| duration, s | 2100 | 1671 |

By task, after against the baseline (sign test, 42 tasks):

- **[R]** Refused exec calls: lower in 23 tasks, equal in 13, higher in 6
  (p = 0.00232).
- **[R]** Exec calls: lower in 22 tasks, equal in 12, higher in 8
  (p = 0.0161).
- **[R]** Cost: lower in 29 tasks, higher in 13 (p = 0.0195).
- **[R]** First-try pass: higher in 12 tasks, equal in 26, lower in 4
  (p = 0.0768). This is not significant at 0.05.
- **[R]** Final pass: lower in 5 tasks, equal in 37, higher in 0
  (p = 0.0625). This is not significant at 0.05.

The 10 failed runs:

- **[R]** 6 runs are the 3 tasks that add a file. tx has no verb for that.
  The baseline failed 5 of these 6 runs.
- **[R]** 3 runs have the class `tool_denied` and no commit. In each, the
  harness denied a shell call that holds a `tx exec` program: the auto
  mode classifier 2 times, a built-in safety check 1 time. tx did not get
  these programs.
- **[R]** 1 run (pydantic-d0ffa0951e, run 1) committed a wrong file. The
  agent put two new methods before `__len__` and not after it. The
  indent and the braces are correct.
- **[I]** No failed run comes from the two parser changes.

Refusals by the first error line (124 of 162 texts recorded for the
baseline, 86 of 99 after):

| refusal | baseline | after |
| --- | --- | --- |
| a field has a bad value in braces | 11 | 19 |
| a text locates several lines | 14 | 13 |
| a value has braces that do not match | 21 | 0 |
| a version is valid only with `lines N..N` | 9 | 11 |
| a value of one line has no block | 13 | 7 |
| the pattern has N matches, not N | 7 | 7 |
| a field has no value | 7 | 1 |
| a value ends with ` }` | 4 | 0 |
| the layout is not canonical | 3 | 1 |

- **[R]** In the 19 refusals for a bad value in braces, 6 lines are
  `last { }` and 4 are `first { }`.
- **[R]** An empty `first` or `last` names a line with no text. The
  follow-up below has the counts.

## Follow-up: the empty first or last

`empty_anchor.py` reads the transcripts of the 84 runs.

- **[R]** 16 of the 99 refused exec calls (16.2%) hold an empty `first`
  or `last`, in 9 of 84 runs and 6 tasks. In 15 of the 16 calls, tx
  reports no other error. In 6 runs, it is in the first exec call.
- **[R]** In the first exec call of a run, the script can check 7 such
  fields against the file. In all 7, the line has no text.
- **[R]** tx had no valid program for a span that starts or ends at a
  blank line. `last { }` got "write `last { VALUE }`", `last {  }` got
  "an empty value goes in a block", and the block got "the text of
  `last` is empty".
- **[R]** The agents wrote an empty `first` or `last` on one line 17
  times, and as a block of one empty line 4 times. For `with`: 3 times
  on one line, 6 times as a block.

After this study, the parser got a change (ADR-0011): `NAME { }` is the
one spelling of an empty value, and an empty `first` or `last` stands
for a line with no text. `empty_anchor.py replay` gives recorded
programs to that tx, on a copy of `before/`.

- **[R]** The 6 first exec calls that tx refused for an empty `first` or
  `last`: tx accepts 3 now. In 2, it now reports a `where` text that
  locates 2 lines. In 1, it reports two other errors of the program.
- **[R]** The 81 first exec calls that hold one program: 37 stay
  accepted, 42 stay refused, and 1 refused call is accepted now. 1 call
  is refused only in the replay: its program holds the shell variable
  `$F`, and the replay runs no shell.
- **[R]** The 558 replies of the single-shot loop, on the same tx: 466
  correct, the same number as before the change. 4 programs have a
  different result, and none of them was correct or is correct now.
- **[I]** The change removes a refusal that had no valid program. The
  recorded runs do not prove a gain in the first-try pass.

## Limits

- **[R]** 2 runs for each task, one model, one harness.
- **[R]** The harness denied 22 calls. A denial can end a run, so the
  final pass also measures the harness.
- **[U]** The two builds ran at different times of the day. The note does
  not measure a change of the model service between them.

## Data

- `r1/`, `r2/`: `results.jsonl`, `summary.md` and the transcripts of
  each run. `pilot/`: the pilot.
- `analyze.py`: the tables of this note.
- `empty_anchor.py`: the counts and the replay of the follow-up.

## Reproduce

Run from the repository root. Needs `bench/corpus/tasks`, which is not in
git. `run.py` is the paid step.

```sh
uv run --no-project --python 3.14 --script bench/run.py \
  --permission-mode auto --tasks <the 42 ids> --out <run dir>
python3 -I research/bench/2026-12-12-agent-after-fixes/analyze.py
```
