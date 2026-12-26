# Batch gate

Runs of 2026-12-26 with `gate.py`: 60 read tasks on Haiku 5.5, two runs for
each build. The old build is d2ea2d7, before the batch work. The new build
takes many places in one `tx peek`, written as `a.rs:40-80 b.rs:brace:12`.
Evidence tags: R (measured), I (inferred).

| Tasks | Build | Runs | Right | Refused calls | Calls | Cost |
| --- | --- | --- | --- | --- | --- | --- |
| Lines in 2 files | old | 30 | 29 | 0 | 60 | USD 0.030 |
| Lines in 2 files | new | 30 | 29 | 0 | 60 | USD 0.030 |
| Blocks in 3 files | old | 30 | 30 | 0 | 166 | USD 0.058 |
| Blocks in 3 files | new | 30 | 30 | 0 | 112 | USD 0.050 |
| Blocks in 1 file | old | 30 | 30 | 2 | 157 | USD 0.060 |
| Blocks in 1 file | new | 30 | 30 | 0 | 105 | USD 0.052 |
| One place (control) | old | 30 | 30 | 0 | 94 | USD 0.035 |
| One place (control) | new | 30 | 30 | 0 | 92 | USD 0.033 |
| Several places | old | 90 | 89 | 2 | 383 | USD 0.148 |
| Several places | new | 90 | 89 | 0 | 277 | USD 0.133 |

"Several places" is the sum of the first three groups. The rule was written in
`gate.py` before the first paid run: calls fall by 10% or more, at most 2
fewer runs are right, and no more calls are refused.

The gate passes: calls fall by 27.7% and cost falls by 10.5%. **[R]** The 95%
intervals are 20.7% to 33.7% for calls and 4.8% to 16.3% for cost, from a
bootstrap over the 45 tasks. **[R]**

- All of the gain is in the block tasks. The new build needed fewer calls in
  40 pairs of runs, more in 3 and the same in 47. **[R]**
- Lines at known numbers show no gain. With the old build, Haiku put several
  `tx peek` commands in one shell call. **[R]**
- With one place, calls and answers stay almost the same. **[R]**
- The two wrong answers, one for each build, name the right lines. They fail
  only because the indent of the code is still in the answer. **[R]**

Haiku also got 60 short questions with no help text, for USD 0.015:

- Asked to write a command for several ranges, 16 of 40 replies used exactly
  `file:N-M file:N-M`. It is the most frequent form. **[R]**
- Asked what a form such as `file:11,95` prints, 19 of 20 replies said a
  range. **[R]** `tx peek` prints two lines. No run in the gate wrote a comma
  between two lines. **[R]** The output has a header such as `11-11` for each
  line, so a wrong guess shows and costs one more call. **[I]**

Limits:

- The author of the notation wrote the tasks. The size of the gain on real
  work is unknown. **[I]**
- The new build has new help text as well as the new notation. The gate cannot
  separate the two.
- The gate denies shell pipes such as `| tail`. This stopped 11 calls with the
  old build and 4 with the new one. Without the pairs that have a denied call,
  calls still fall by 26.3%. This check was added after the runs. **[R]**
- Only `tx peek` and Haiku were measured. The other batch commands were not.

`rows.jsonl` has one row for each run and `probe.jsonl` one for each question.
The transcripts are on one machine and not in the repository.
