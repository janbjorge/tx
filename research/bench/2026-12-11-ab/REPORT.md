# A/B run of the brace guard, replace alignment, version-free spans and help fix

Date: 2026-12-11. Model: claude-sonnet-5-5. Runner: `bench/run.py` (mode A).

## Correction of 2026-12-12

The first counts in this report are wrong. Agents often chain `tx exec`
with `tx diff` in one shell call, and the shell exits with the code of
`tx diff`. `run.py` then counted a refused program as accepted. d8f4646
fixes `run.py`, and `run.py rescore` counted each run again from its
transcripts. The old rows are in `results.v1.jsonl`, and the `summary.md`
of each run has the new numbers.

Both runs of each build, 40 task runs for each build:

| measure | old | new | fix | insert |
|---|---|---|---|---|
| final pass | 35/40 | 37/40 | 35/40 | 36/40 |
| first-try pass | 8/40 | 15/40 | 15/40 | 16/40 |
| pass with no refusal | 6/40 | 10/40 | 9/40 | 15/40 |
| refusals / exec calls | 82/149 (55.0%) | 85/152 (55.9%) | 55/126 (43.7%) | 50/96 (52.1%) |

The insert build is 31ce50a, with the insert alignment. Its runs are
`insert-r1` and `insert-r2`.

Refusal classes after 05a36f7 (`bench/shapes.py transcripts`):

| class | old | new | fix | insert |
|---|---|---|---|---|
| braces | 15 | 14 | 12 | 11 |
| `first` or `last` missing | 6 | 23 | 11 | 9 |
| version | 14 | 10 | 7 | 3 |
| too little indent | 15 | 8 | 5 | 1 |
| block form | 11 | 6 | 3 | 4 |
| ambiguous `where` | 2 | 1 | 3 | 6 |
| other | 19 | 23 | 14 | 16 |

The sections below keep the first counts.

## Summary

- Refusals per `tx exec` call: 41/149 (27.5%) on the old build, 38/152 (25.0%) on b571d66, and 29/126 (23.0%) with the help fix.
- Version refusals: 5, 3 and 0.
- On b571d66, agents left out `first` and `last`: 10 refusals, against 0 on the old build. In b571d66, two help lines about the optional version stood between `target { lines N..N }` and `first`. Inference: the agents read those lines as the end of the target. e21df92 removed the two lines, and the count fell to 1.
- Final pass did not change: 35, 37 and 35 of 40. Most failed task runs ended as `tool_denied`. Inference: in this setup, final pass does not measure tx.
- With the help fix, braces are the top class of refusals: 15 of 29. 14 of them are in the anchor fields `first`, `last` and `where`.
- Each build ran twice on one day. Inference: differences of 2 or 3 task runs are noise.

## Setup

- Builds:
  - old: 328714e, the commit before the brace guard.
  - new: b571d66. It has the brace guard (3b08452), replace alignment (3fe94d5) and version-free spans (b571d66).
  - fix: b571d66 with the help change of e21df92 copied in (`crates/tx-lang/src/reference.rs` and `docs/exec.md`). The binary is the same as at e21df92.
- Each build is an export of its commit in its own directory under /tmp. The `bench/` folder of the working tree is copied in. `run.py` builds `tx-cli` in release mode in that directory and puts its `target/release` first on PATH.
- Command, two runs for each build:
  `uv run --no-project --python 3.14 --script <tree>/bench/run.py --permission-mode auto --tasks <the 20 ids> --out <run dir>`
- Tasks: the 20 tasks of `research/bench/2026-12-11-guard/trial`: `argo-helm-df489cde94`, `argo-helm-e29e3b6c35`, `bubbletea-351d2159f8`, `bubbletea-f3d74b724c`, `fastapi-23e4a10434`, `ghostty-e8b858cc66`, `gleam-7e623aa83d`, `gleam-b856a305b4`, `hono-241ae4c72b`, `hono-28e8572cd2`, `ohmyzsh-fab613bd93`, `okhttp-30aa589761`, `okhttp-b7910e4b4f`, `phoenix-da518c2f87`, `pydantic-199b6ff8c1`, `pydantic-7d5a754994`, `tinygrad-3cb786f447`, `tinygrad-aed9e1288f`, `tmux-377a810168`, `tmux-853977c7b6`.
- Data: one folder for each run (`old-r1` to `fix-r2`) with `results.jsonl`, `summary.md` and the gzip transcripts.

## Results

Both runs of a build together: 40 task runs for each build. The `summary.md` of each run has the numbers for that run.

| measure | old | new | fix |
|---|---|---|---|
| final pass | 35/40 | 37/40 | 35/40 |
| first-try pass | 23/40 | 23/40 | 22/40 |
| pass with no refusal | 19/40 | 19/40 | 21/40 |
| refusals / exec calls | 41/149 (27.5%) | 38/152 (25.0%) | 29/126 (23.0%) |
| denied tool calls | 33 | 30 | 37 |
| cost, USD | 3.11 | 2.95 | 2.63 |
| cost per task run, USD | 0.078 | 0.074 | 0.066 |

## Refusal classes

A refusal is a `tx exec` call, not `--help`, whose tool result is an error and is not a permission denial. The first `error:` line of the result gives the class. The classes are checked in this order:

| class | the first error line | old | new | fix |
|---|---|---|---|---|
| version | says "needs a version" | 5 | 3 | 0 |
| `first` or `last` missing | expects `first` or `last`, or says that the statement has no `first` or `last` field | 0 | 10 | 1 |
| braces | contains "brace" | 14 | 8 | 15 |
| too little indent | says "too little indent" | 5 | 3 | 3 |
| block form | contains "block", "has no value" or "has no closing" | 6 | 4 | 1 |
| other | none of the above | 11 | 10 | 9 |

Brace refusals by the field that the error line names:

| field | old | new | fix |
|---|---|---|---|
| `last` | 4 | 2 | 7 |
| `first` | 1 | 3 | 4 |
| `where` | 0 | 3 | 3 |
| `with` | 1 | 0 | 1 |
| no field | 8 | 0 | 0 |

The old build says "a value with braces goes in a block" and names no field.

## Spans in the programs

This counts the statements of `tx exec` programs that have `target { lines N..N }`. It includes programs that tx refused and calls that the permission layer denied.

| | old | new | fix |
|---|---|---|---|
| statements with `target { lines N..N }` | 181 | 167 | 127 |
| without `first` | 4 | 35 | 2 |
| without `@vN` | 39 | 139 | 86 |

## Failed task runs

| build | `tool_denied` | `wrong_result` |
|---|---|---|
| old | 5 | 0 |
| new | 3 | 0 |
| fix | 4 | 1 |

`classify` in `bench/run.py` gives the class. `tool_denied`: the agent did not commit, and the permission layer denied at least one tool call. `wrong_result`: the agent committed, but a file differs from the after tree of the task.

The one `wrong_result` is okhttp-30aa589761 in `fix-r1`. The agent committed, but `CertificatePinnerKotlinTest.kt` differs from the after tree. tx refused 3 of its 5 `tx exec` calls. The first refusal was `where { when { }`: exit 3, "the value of `where` has braces that do not match".

## Limits

- One day, two runs for each build, 40 task runs for each build.
- The span counts come from the program text, not from the tx parser.
