# Read flags and peek blocks

Runs of 2026-12-23 with `gate.py`: 60 search tasks on Haiku 5.5, two runs
for each build. It is the gate of part 1 in `plans/three-gaps.md`. The old
build is ca8b1b3 (0.16.0). The new build adds `tx find -i`, `-g`, `-A` and
`tx peek FILE brace:N`. Evidence tags: R (measured), I (inferred).

| Tasks | Build | Runs | Right | Refused calls | Calls | Cost |
| --- | --- | --- | --- | --- | --- | --- |
| Ignore case | old | 30 | 30 | 7 | 77 | USD 0.030 |
| Ignore case | new | 30 | 30 | 0 | 71 | USD 0.029 |
| Lines after a hit | old | 30 | 29 | 0 | 92 | USD 0.029 |
| Lines after a hit | new | 30 | 30 | 1 | 91 | USD 0.028 |
| Some files only | old | 30 | 30 | 0 | 60 | USD 0.030 |
| Some files only | new | 30 | 30 | 0 | 60 | USD 0.030 |
| A block | old | 30 | 30 | 23 | 138 | USD 0.045 |
| A block | new | 30 | 30 | 0 | 107 | USD 0.038 |
| All | old | 120 | 119 | 30 | 367 | USD 0.134 |
| All | new | 120 | 120 | 1 | 329 | USD 0.125 |

The gate passes: refused calls fall by more than half, and right answers do
not fall. **[R]**

- The gain is from `brace:N` in `tx peek` and from `-i`. **[R]**
- `-g` and `-A` show no gain here. No new run used `-g`, and 2 used
  `-A`. Their reason stays the refused calls in the old sessions, which the
  plan counts. **[R]**

Limits:

- The author of the flags wrote the tasks, and each group fits one flag. The
  size of the gain on real work is unknown. **[I]**
- In the first 6 pairs the old build always ran first.
- One run of the script crashed. Some paid runs can have no row, so the real
  cost is higher than the table.

`rows.jsonl` has one row for each run. The transcripts are on one machine
and not in the repository.
