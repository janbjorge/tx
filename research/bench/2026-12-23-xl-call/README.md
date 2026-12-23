# Haiku and Sonnet on the call notation

Runs of 2026-12-23 with `bench/run.py` in mode A: the agent gets the diff of
a real commit and must make it with `tx` alone. Evidence tag: R (measured).

| Run | Build | Tasks | Right | First try | Refused | Cost |
| --- | --- | --- | --- | --- | --- | --- |
| `run/`, Haiku 5.5 | a7038c5 | 1,000 random, seed 7 | 986 | 899 | 96 | USD 3.88 |
| `sonnet/`, Sonnet 5.6 | 1f84494 | 200 random, not in `run/` | 199 | 193 | 6 | USD 8.15 |

The 95% interval of the first try is 87.9% to 91.6% for Haiku and 93.0% to
98.3% for Sonnet. The Haiku XL run of 2026-12-13, on an older notation, had
971 right and 838 on the first try on the same 1,000 tasks.

## Refusals

The first refusal of a Haiku task was most often quoted text in several
places (24 tasks), the wrong form of `replace` (19), or quoted text that is
not in the file (13). Commit 1f84494 accepts `file` with `find`, which was
the cause of 18 of the 19. The Sonnet refusals were quoted text in several
places (4), a pattern over several lines (1), and an empty `new` (1).

A rerun of the 107 Haiku tasks that failed or had a refusal gave 56 on the
first try before 1f84494 and 64 after it. That gap can be chance.

## Ideas that the data does not support

- Accept an empty `new` in `insert` as one empty line. In the 4 recorded
  cases, the real commit has no empty line there.
- End the file with a newline when a call writes its last line. When a commit
  changes the last line of a file with no final newline, 8 add the newline and
  20 do not.
- Accept code on the line of the opening quotes. Haiku wrote it in 9 first
  refusals, and Sonnet in 0 of 200 tasks.

The transcripts are on one machine and not in the repository.
