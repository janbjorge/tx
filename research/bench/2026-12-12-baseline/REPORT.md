# Baseline run for scope, each and copy

Date: 2026-12-12. This is task 0d of the scope, each and copy plan.
Model: claude-sonnet-5-5 (`--model sonnet`, the default of `run.py`).
Runner: `bench/run.py` (mode A).

The first version of this report (a46de11) gave 28/40 first-try passes on
the standard 20. That count took a refused program for an accepted one
when the agent ran `tx diff` after `tx exec` in the same shell call.
d8f4646 fixes `run.py`, and `run.py rescore` counted both runs again from
their transcripts. The old rows are in `results.v1.jsonl`.

## Setup

- Build: a `git archive` export of ea1750f in its own directory under
  /tmp. `run.py` built `tx-cli` 0.4.0 in release mode in that directory
  and put its `target/release` first on PATH.
- The export has the `run.py` of ea1750f, so it has the DENY fix of
  51f7bb2. The corpus is not in git, so `bench/corpus/tasks` of the
  working tree is linked into the export.
- Command, two runs:
  `uv run --no-project --python 3.14 --script <tree>/bench/run.py --permission-mode auto --tasks <the 42 ids> --out <run dir>`
- Tasks: 42. They are the 27 targeted tasks of `bench/shapes.py corpus` and
  the 20 standard tasks of the A/B runs of 2026-12-11. 5 tasks are in
  both lists: bubbletea-f3d74b724c, fastapi-23e4a10434, hono-241ae4c72b, tinygrad-3cb786f447, tmux-377a810168.
- Data: `base-r1` and `base-r2`, each with `results.jsonl`, `summary.md`
  and the gzip transcripts.

## Results

The numbers are for both runs together. A task run counts once for each
list that holds its task.

| measure | standard 20 | targeted 27 | all 42 |
|---|---|---|---|
| final pass | 40/40 | 49/54 | 79/84 |
| first-try pass | 16/40 | 10/54 | 24/84 |
| pass with no refusal | 14/40 | 10/54 | 22/84 |
| refusals / exec calls | 61/114 (53.5%) | 121/204 (59.3%) | 162/285 (56.8%) |
| denied tool calls | 2 | 12 | 14 |
| cost per task run, USD | 0.057 | 0.083 | 0.073 |

## The standard 20 against the earlier builds

All columns use the count of d8f4646. The old, new, fix and insert runs
are in `research/bench/2026-12-11-ab/`.

| measure | old | new | fix | insert | baseline |
|---|---|---|---|---|---|
| final pass | 35/40 | 37/40 | 35/40 | 36/40 | 40/40 |
| first-try pass | 8/40 | 15/40 | 15/40 | 16/40 | 16/40 |
| pass with no refusal | 6/40 | 10/40 | 9/40 | 15/40 | 14/40 |
| refusals / exec calls | 82/149 (55.0%) | 85/152 (55.9%) | 55/126 (43.7%) | 50/96 (52.1%) | 61/114 (53.5%) |
| denied tool calls | 33 | 30 | 37 | 23 | 2 |
| cost per task run, USD | 0.078 | 0.074 | 0.066 | 0.060 | 0.057 |

The first-try pass did not change from the fix and insert builds. The
final pass went to 40/40, and the denied calls fell to 2. That agrees
with the DENY fix of 51f7bb2, because pipes into `head`, `tail`, `grep`,
`wc` and `sort` now run. The baseline also has the insert alignment of
31ce50a and the help change of 06bbf1e.

## Failures

All 5 failed task runs are `wrong_result`. The agent committed, but a
file that the task adds is missing. Three tasks add a file:
fastapi-5cd0678fb6, fastapi-b5e1562a1e and hono-7195c24860. tx cannot
create files, because the create verb (D6) is not built. Each other task
run passed.

One run of these three tasks passed. In `base-r2`, the agent made an
empty `.github/pr-submit.yml` for fastapi-5cd0678fb6 with `touch` and
filled it with tx. The auto permission mode let `touch` run.

## Refusal classes

The source is `bench/shapes.py transcripts research/bench/2026-12-12-baseline`
after 05a36f7, for all 42 tasks and both runs. The first error line of a
refusal gives its class.

| class | refusals |
|---|---|
| braces | 36 |
| `first` or `last` missing | 25 |
| version | 4 |
| too little indent | 2 |
| block form | 28 |
| ambiguous `where` | 16 |
| other | 51 |
| total | 162 |

The most frequent "other" error is "a version is valid only with
`lines N..N`", 11 times. The agent wrote `@vN` on a file whose target is
not a span. 4 "other" errors say that a file does not exist. These come
from the three tasks that add a file.

## Addressing forms

The agents wrote these forms in the 285 `tx exec` programs that they sent:

| form | count |
|---|---|
| target lines | 308 |
| place line | 218 |
| target line | 195 |
| target all lines | 115 |
| place lines | 50 |
| target region | 33 |
| place file edge | 13 |
| place block | 8 |
| target block | 5 |

## Use for the gate

Gate 3 of D-d compares the first-try passes on the standard 20. This
baseline gives 16 of 40.
