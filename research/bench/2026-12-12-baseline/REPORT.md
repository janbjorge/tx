# Baseline run for scope, each and copy

Date: 2026-12-12. This is task 0d of the scope, each and copy plan.
Model: claude-sonnet-5-5 (`--model sonnet`, the default of `run.py`).
Runner: `bench/run.py` (mode A).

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
| first-try pass | 28/40 | 30/54 | 52/84 |
| refusals / exec calls | 24/114 (21.1%) | 55/204 (27.0%) | 70/285 (24.6%) |
| denied tool calls | 2 | 12 | 14 |
| cost per task run, USD | 0.058 | 0.083 | 0.073 |

## The standard 20 against the earlier builds

The old, new and fix columns come from
`research/bench/2026-12-11-ab/REPORT.md`.

| measure | old | new | fix | baseline |
|---|---|---|---|---|
| final pass | 35/40 | 37/40 | 35/40 | 40/40 |
| first-try pass | 23/40 | 23/40 | 22/40 | 28/40 |
| refusals / exec calls | 41/149 (27.5%) | 38/152 (25.0%) | 29/126 (23.0%) | 24/114 (21.1%) |
| denied tool calls | 33 | 30 | 37 | 2 |
| cost per task run, USD | 0.078 | 0.074 | 0.066 | 0.058 |

The baseline differs from the fix build in three changes: the insert
alignment of 31ce50a, the help change of 06bbf1e and the DENY fix of
51f7bb2. Runs also differ by chance. So this table does not show which
change gave the gain. The drop in denied calls agrees with the DENY fix,
because pipes into `head`, `tail`, `grep`, `wc` and `sort` now run.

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

The source is `bench/shapes.py transcripts research/bench/2026-12-12-baseline`,
for all 42 tasks and both runs. That counter puts 5 permission denials
into the class "other". The table leaves them out, so the total is the
same as the 70 refusals that `run.py` counts.

| class | refusals |
|---|---|
| `first` or `last` missing | 15 |
| braces | 13 |
| block form | 13 |
| ambiguous `where` | 5 |
| too little indent | 1 |
| version | 0 |
| other | 23 |
| total | 70 |

The most frequent "other" error is "a version is valid only with
`lines N..N`", 7 times. The agent wrote `@vN` on a file whose target is
not a span. 5 "other" errors say that a file does not exist. These come
from the three tasks that add a file.

## Addressing forms

The agents wrote these forms in the 290 `tx exec` programs that they sent:

| form | count |
|---|---|
| target lines | 316 |
| place line | 236 |
| target line | 205 |
| target all lines | 128 |
| place lines | 50 |
| target region | 33 |
| place file edge | 13 |
| place block | 8 |
| target block | 5 |

## Use for the gate

Gate 3 of D-d compares the first-try passes on the standard 20. This
baseline gives 28 of 40.
