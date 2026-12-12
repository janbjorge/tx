# Block-brace help example against the fix baseline

Date: 2026-12-12. Model: claude-sonnet-5-5. Runner: `bench/run.py`
(mode A). **[R]**

## Summary

The tested commit is `822251d`. It follows `06bbf1e`. **[R]**
`06bbf1e` adds a block-brace `replace` example to `tx exec` help.
It says `expect` must be a whole number above 0.
It says two statements cannot edit the same line. **[R]**
`822251d` changes skill docs only.
Help text at `822251d` is the help text of `06bbf1e`. **[R]**

The fix numbers are the fix column of
`research/bench/2026-12-11-ab/REPORT.md`. Each column is 40 task
runs, two runs of the same 20 tasks. **[R]**

| measure | fix | help-example |
|---|---|---|
| final pass | 35/40 | 36/40 |
| first-try pass | 22/40 | 25/40 |
| pass with no refusal | 21/40 | 23/40 |
| refusals / exec calls | 29/126 (23.0%) | 23/104 (22.1%) |
| brace refusals | 15 | 11 |
| brace field `last` | 7 | 4 |
| brace field `first` | 4 | 3 |
| brace field `where` | 3 | 3 |
| brace field `with` | 1 | 1 |
| denied tool calls | 37 | 23 |
| cost, USD | 2.63 | 2.50 |
| cost per task run, USD | 0.066 | 0.062 |

Every brace error line names `last`, `first`, `where`, or `with`.
The unnamed-field count is 0 here and 0 on fix. **[R]**

The fix report calls a gap of 2 or 3 task runs noise. **[R]**
Final pass here is 1 task run above fix. **[R]**
That gap sits in the same band. **[I]**
Brace refusals are 4 below the fix count. **[R]**
These counts are findings only.

## Setup

- Short hash from `git rev-parse --short HEAD`: `822251d`.
  Full hash: `822251d8038ada83711423ac84cfb26d7c6a0da6`. **[R]**
- The parent of `822251d` is `06bbf1e`. **[R]**
- The diff from `06bbf1e` to HEAD is two skill files. **[R]**
- `bench/run.py` builds `tx-cli` in release mode in this tree.
  It puts `target/release` first on `PATH`. **[R]**
- Tracked Rust sources were clean. **[R]**
- The command omits `--jobs`. The runner used 4 jobs. **[R]**
- The transcript init event names `claude-sonnet-5-5`.
  Permission mode is `auto`. Tools are Bash only.
  Isolation leaks: 0 tasks. **[R]**
- r1 exited 0. Wall time was 129 s.
  r2 exited 0. Wall time was 146 s.
  The runs were one after the other. **[R]**
- `summary.md` adds task durations: 429 s in r1 and 514 s in r2.
  Parallel tasks are added as separate times. **[R]**

Command for r1. r2 uses the same arguments and
`--out research/bench/2026-12-12-help-example/r2`. **[R]**

```
uv run --no-project --python 3.14 --script bench/run.py --permission-mode auto --tasks argo-helm-df489cde94 argo-helm-e29e3b6c35 bubbletea-351d2159f8 bubbletea-f3d74b724c fastapi-23e4a10434 ghostty-e8b858cc66 gleam-7e623aa83d gleam-b856a305b4 hono-241ae4c72b hono-28e8572cd2 ohmyzsh-fab613bd93 okhttp-30aa589761 okhttp-b7910e4b4f phoenix-da518c2f87 pydantic-199b6ff8c1 pydantic-7d5a754994 tinygrad-3cb786f447 tinygrad-aed9e1288f tmux-377a810168 tmux-853977c7b6 --out research/bench/2026-12-12-help-example/r1
```

The 20 task ids match the fix report. **[R]**

- `argo-helm-df489cde94`
- `argo-helm-e29e3b6c35`
- `bubbletea-351d2159f8`
- `bubbletea-f3d74b724c`
- `fastapi-23e4a10434`
- `ghostty-e8b858cc66`
- `gleam-7e623aa83d`
- `gleam-b856a305b4`
- `hono-241ae4c72b`
- `hono-28e8572cd2`
- `ohmyzsh-fab613bd93`
- `okhttp-30aa589761`
- `okhttp-b7910e4b4f`
- `phoenix-da518c2f87`
- `pydantic-199b6ff8c1`
- `pydantic-7d5a754994`
- `tinygrad-3cb786f447`
- `tinygrad-aed9e1288f`
- `tmux-377a810168`
- `tmux-853977c7b6`

Each run directory holds `results.jsonl`, `summary.md`, and gzip
transcripts. **[R]**

## Results

Per run, from `summary.md` and `results.jsonl`. The both column is
the sum. **[R]**

| measure | r1 | r2 | both |
|---|---|---|---|
| final pass | 18/20 | 18/20 | 36/40 |
| first-try pass | 12/20 | 13/20 | 25/40 |
| pass with no refusal | 11/20 | 12/20 | 23/40 |
| refusals / exec calls | 10/45 (22.2%) | 13/59 (22.0%) | 23/104 (22.1%) |
| denied tool calls | 12 | 11 | 23 |
| cost, USD | 1.23 | 1.27 | 2.50 |

Raw cost is USD 1.2306179 in r1 and USD 1.2680297 in r2.
The sum is USD 2.4986476, which is USD 2.50 to the cent.
USD 2.50 over 40 runs is USD 0.062 per task run. **[R]**
The fix raw sum is USD 2.6255980, which is USD 2.63 to the cent,
or USD 0.066 per task run. **[R]**

## Refusal classes

A refusal is a `tx exec` call that sends a program.
A help call is not a refusal.
A permission denial is not a refusal.
The class is the first line that starts with `error:`.
The checks run in the order of the table. **[R]**
This is the rule in the fix report.
The same check on the fix transcripts matches that report:
version 0, missing 1, braces 15, indent 3, block form 1, other 9. **[R]**
The fix missing line expects field `first`. **[R]**
Class counts here come from the gzip transcripts.
For every task they match `exec_rejects` in `results.jsonl`. **[R]**

| class | the first error line | fix | help-example |
|---|---|---|---|
| version | says "needs a version" | 0 | 1 |
| `first` or `last` missing | expects `first` or `last`, or says that the statement has no `first` or `last` field | 1 | 0 |
| braces | contains "brace" | 15 | 11 |
| too little indent | says "too little indent" | 3 | 0 |
| block form | contains "block", "has no value" or "has no closing" | 1 | 3 |
| other | none of the above | 9 | 8 |

Brace refusals by the field that the error line names:

| field | fix | help-example |
|---|---|---|
| `last` | 7 | 4 |
| `first` | 4 | 3 |
| `where` | 3 | 3 |
| `with` | 1 | 1 |
| no field | 0 | 0 |

Five brace lines say "braces that do not match".
Six say "bad value in braces". **[R]**
A search of every first error line finds 0 hits for "above 0".
A search of every first error line finds 0 hits for "same line". **[R]**

Per run: **[R]**

| class | r1 | r2 | both |
|---|---|---|---|
| version | 1 | 0 | 1 |
| `first` or `last` missing | 0 | 0 | 0 |
| braces | 6 | 5 | 11 |
| too little indent | 0 | 0 | 0 |
| block form | 1 | 2 | 3 |
| other | 2 | 6 | 8 |

In r2, 4 of 5 brace refusals are one task, `ghostty-e8b858cc66`.
That task passed. It has 6 of the 13 refusals in r2. **[R]**
One task can move the pooled brace total. **[I]**
The `other` class is 2 in r1 and 6 in r2. **[R]**

Two r2 lines say a version is valid only with `lines N..N`
(`gleam-b856a305b4`, `okhttp-30aa589761`).
The version class needs the words "needs a version".
Those two lines stay in `other`. **[R]**
One r2 line on `bubbletea-f3d74b724c` expects field `target`.
The missing class covers fields `first` and `last` only.
That line stays in `other`. **[R]**

## Failed task runs

`classify` in `bench/run.py` gives the class.
`tool_denied`: the agent did not commit, and the permission layer
denied at least one tool call.
`wrong_result`: the agent committed, but a file differs from the
after tree. **[R]**

| run | `tool_denied` | `wrong_result` |
|---|---|---|
| r1 | 1 | 1 |
| r2 | 2 | 0 |
| both | 3 | 1 |
| fix (both) | 4 | 1 |

- r1 `fastapi-23e4a10434` is `wrong_result`. The agent committed.
  `fastapi/routing.py` differs from the after tree.
  Exec refusals: 0. Denied tool calls: 2. **[R]**
- `hono-28e8572cd2` is `tool_denied` in both runs.
  The agent did not commit.
  `handler.ts` and `handler.test.ts` differ. **[R]**
  r1 has one exec refusal: the pattern has 4 matches, not 2. **[R]**
  r2 has 0 exec calls and 1 denied tool call. **[R]**
- r2 `ohmyzsh-fab613bd93` is `tool_denied`.
  The one exec call exited 0. The agent did not commit.
  `lib/termsupport.zsh` differs. Denied tool calls: 2. **[R]**
- Fix r2 failed the same two `tool_denied` tasks:
  `hono-28e8572cd2` and `ohmyzsh-fab613bd93`. **[R]**

Three of the four failed runs are `tool_denied`. **[R]**
The fix report infers one point about this setup. **[R]**
Final pass there does not measure tx. **[R]**
Most failed runs there were `tool_denied`. **[R]**
The same pattern is present here. **[I]**

## Anomalies

- r1 `pydantic-7d5a754994` passed.
  One refusal says that `lines N..N` needs a version.
  The shell command starts with `tx undo`.
  The tool text starts with `REVERTED tx#2`, then that error. **[R]**
  `r1/summary.md` lists `REVERTED tx#2` as the reject line.
  `run.py` keeps the first line after the exit code. **[R]**
  This file uses the first `error:` line, as the fix report does. **[R]**
- Harness errors, timeouts, and budget stops are 0. **[R]**

## Limits

- One day, two runs, 40 task runs. **[R]**
- `results.jsonl` stores only the first 3 reject texts.
  The class table uses the full transcript. **[R]**
- This file records no span counts.
