# Call notation trials, 2026-12-22

Findings on a second spelling for `tx exec` programs, which looks like
Python. It was compared with the pipe notation. This file states findings
only.

The raw run data (summaries, transcripts, and scripts) is under
`research/bench/2026-12-22-*` on one machine. It is not in the repository.

## Method

A wrapper in front of `tx` read the Python form and sent the edit on in
the pipe notation. The program was read and never run. Each arm is one
round. A task is right when the files match the expected files. It is clean
when it is also right, with no refused program and no undo.

## 200 word tasks, Haiku 5.5

The arms are pipe, the Python form with the full help, and the Python form
with a simpler help.

| Measure | Pipe | Full help | Simpler help |
| --- | --- | --- | --- |
| Right | 193 | 190 | 189 |
| Right with the first program accepted | 162 | 179 | 180 |
| Tasks with a refusal | 46 | 19 | 9 |
| Tasks with an undo | 12 | 18 | 6 |
| Clean | 142 | 160 | 174 |
| Cost in USD | 0.937 | 0.892 | 0.817 |

- **[R]** The figures above come from the run results and transcripts.
- **[R]** These 200 tasks were also used to tune the help. They do not
  test the help on fresh input.
- **[R]** The run in `python/` had half of its help missing, because of a
  wrapper bug. It is not an arm in the table.
- **[I]** The Python form gets more first programs accepted and more clean
  tasks. It does not get more right results.

## 100 fresh tasks

| Measure | Sonnet, pipe | Sonnet, Python form | Haiku, call notation |
| --- | --- | --- | --- |
| Right | 99 | 99 | 98 |
| Right with the first program accepted | 97 | 96 | 88 |
| Tasks with a refusal | 3 | 2 | 9 |
| Tasks with an undo | 0 | 0 | 2 |
| Clean | 96 | 97 | 87 |
| Cost in USD | 4.538 | 3.949 | 0.403 |

- **[R]** The models are Sonnet 5.6 and Haiku 5.5. The Haiku arm ran the
  final call notation. Pipe was not run on Haiku on these tasks.
- **[I]** On Sonnet the two spellings tie.

## 400 diff tasks, Haiku

This is an earlier run of the Python form.

| Measure | Pipe | Python form |
| --- | --- | --- |
| Right | 392 | 396 |
| Right with the first program accepted | 290 | 331 |
| Right with no refusal | 272 | 328 |
| Clean | 210 | 320 |
| Cost in USD | 2.34 | 1.51 |

- **[R]** In the pipe arm, the most frequent refusals were a missing
  `first` field (40) and an unknown kind of line (25).
- **[R]** In the Python arm, the most frequent refusals were quotes of
  `find` or `new` on their own lines (26 and 11), and an `expect` argument
  in `replace` (10).

## Reader rules and help size

- **[R]** A replay of 1,408 recorded programs tested the block end rule. All
  996 programs that were accepted before still read the same. 9 more were
  accepted.
- **[R]** The notation help has 203 lines for pipe and 85 lines for the
  Python form.
- **[R]** Only 2 programs of the live Haiku run held triple quotes in code.

## Not tested

- Several agents that edit one file.
- Long tasks with many edits.
- Models of other vendors.
- Repeated rounds of one arm, so no spread is known.
