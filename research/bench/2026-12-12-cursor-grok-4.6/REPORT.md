# Cursor CLI run of the standard 20 tasks

Date: 2026-12-12. Model flag: `cursor-grok-4.6-high`.
Runner: `bench/run.py` with `--runner cursor` (mode A). **[R]**

This file records one run. The run has 20 task runs. **[R]**
The process is Cursor CLI (`agent -p`). **[R]**
Each init event names the model `Grok 4.6 High`. **[R]**
`research/bench/2026-12-11-ab` uses `claude-sonnet-5-5`, the
claude CLI, and two runs of these tasks. **[R]**
This file is a separate record.
It is not an A/B pair with that report. **[R]**

## Summary

| measure | run1 |
|---|---|
| final pass | 20/20 |
| first-try pass | 16/20 |
| pass with no refusal | 16/20 |
| refusals / exec calls | 4/28 (14.3%) |
| help calls | 20 |
| tool calls | 153 |
| denied tool calls | 0 |
| non-tx calls | 21 |
| duration total | 942 s |
| isolation leaks | 18 tasks |
| failed task runs | 0 |

`run1/summary.md` is the source of these totals. **[R]**
`results.jsonl` has the same pass, exec, and reject counts. **[R]**
Duration total adds the 20 task times.
The tasks ran in 4 jobs. **[R]**
The process wall time was 279 s.
`elapsed_ms` is 278564. **[R]**
`cost_usd` is null on all 20 rows. **[R]**
The result event has no `total_cost_usd` field. **[R]**
`summary.md` prints USD 0.00. A null cost adds as 0. **[R]**

## Setup

- Short hash: `9fde5cb`.
  Full hash: `9fde5cb77ae3277291cc87e5d587ef5f20a96449`. **[R]**
- `git diff --stat HEAD` is empty.
  Tracked files match that commit. **[R]**
- Task files live in `bench/corpus/tasks`.
  That path is untracked. **[R]**
- `bench/run.py` builds `tx-cli` in release mode in this tree.
  It puts `target/release` first on `PATH`. **[R]**
- The cursor argv is `agent -p` with `--output-format
  stream-json`, `--model`, `--trust`, `--force`, and
  `--workspace` set to the task temp dir. **[R]**
- The command below does not pass `--permission-mode`.
  The cursor branch does not send that flag. **[R]**
- Every init event has `permissionMode` `default`. **[R]**
- The run exited 0. **[R]**

```
uv run --no-project --python 3.14 --script bench/run.py --runner cursor --model cursor-grok-4.6-high --jobs 4 --tasks argo-helm-df489cde94 argo-helm-e29e3b6c35 bubbletea-351d2159f8 bubbletea-f3d74b724c fastapi-23e4a10434 ghostty-e8b858cc66 gleam-7e623aa83d gleam-b856a305b4 hono-241ae4c72b hono-28e8572cd2 ohmyzsh-fab613bd93 okhttp-30aa589761 okhttp-b7910e4b4f phoenix-da518c2f87 pydantic-199b6ff8c1 pydantic-7d5a754994 tinygrad-3cb786f447 tinygrad-aed9e1288f tmux-377a810168 tmux-853977c7b6 --out research/bench/2026-12-12-cursor-grok-4.6/run1
```

The 20 task ids match `research/bench/2026-12-11-ab/REPORT.md`. **[R]**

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

`run1/` holds `results.jsonl`, `summary.md`, and gzip
transcripts. **[R]**

## Results

All 20 tasks passed. **[R]**
First-try pass means the task passed and the first exec
call exited 0. That count is 16/20. **[R]**
Pass with no refusal is 16/20. **[R]**
The same four tasks hold every exec refusal. **[R]**
Each of those four later committed.
Each matched the after tree. **[R]**
Help calls are 20. Each task has one help call. **[R]**
Tool calls are 153.
That is 132 `shellToolCall` and 21 `readToolCall`. **[R]**
Denied tool calls are 0. **[R]**

## Refusal classes

A refusal is one `tx exec` call that sends a program.
A help call is not a refusal.
A permission denial is not a refusal.
The class comes from the first line that starts with `error:`.
The checks run in the order of the table. **[R]**
This is the rule in `research/bench/2026-12-11-ab/REPORT.md`. **[R]**
The class counts sum to `exec_rejects` in `results.jsonl`. **[R]**

| class | the first error line | run1 |
|---|---|---|
| version | says "needs a version" | 0 |
| `first` or `last` missing | expects `first` or `last`, or says that the statement has no `first` or `last` field | 0 |
| braces | contains "brace" | 2 |
| too little indent | says "too little indent" | 1 |
| block form | contains "block", "has no value" or "has no closing" | 0 |
| other | none of the above | 1 |

Brace refusals by the field that the error line names:

| field | run1 |
|---|---|
| `last` | 0 |
| `first` | 1 |
| `where` | 1 |
| `with` | 0 |
| no field | 0 |

The four refusals:

- `bubbletea-351d2159f8` is other. The first error line is
  below. The task then passed. **[R]**

```
error: the pattern has no match in .github/dependabot.yml
```

- `gleam-b856a305b4` is braces. The line names `first`. **[R]**

```
error: the value of `first` has braces that do not match
```

- `hono-241ae4c72b` is braces. The line names `where`.
  The same result repeats that line.
  It then says the program was rejected with 2 errors.
  The call counts once. **[R]**

```
error: the value of `where` has braces that do not match
```

- `okhttp-30aa589761` is too little indent.
  The first line names `last`.
  The same result then has a second error line.
  That line does not say "needs a version".
  The version class stays 0. **[R]**

```
error: a line of the value of `last` has too little indent
error: a version is valid only with `lines N..N`
```

## Non-tx calls

`run.py` counts a completed non-shell call as non-tx. **[R]**
It also counts a shell call when the text fails the `tx`
prefix check. **[R]**
All 21 non-tx calls are `readToolCall`. **[R]**
Every path is under `/Users/janbjorge/.claude/`. **[R]**
No path is a file in the task workspace. **[R]**
No completed call is a write tool or an edit tool. **[R]**
Every shell call matches the `tx` prefix check. **[R]**

| calls | path |
|---|---|
| 11 | `/Users/janbjorge/.claude/plugins/cache/ponytail/ponytail/5.3.3/skills/ponytail/SKILL.md` |
| 5 | `/Users/janbjorge/.claude/skills/karpathy-guidelines/SKILL.md` |
| 2 | `/Users/janbjorge/.claude/plugins/cache/karpathy-skills/andrej-karpathy-skills/1.0.0/skills/karpathy-guidelines/SKILL.md` |
| 1 | `/Users/janbjorge/.claude/plugins/cache/caveman/caveman/5.1.0/skills/caveman/SKILL.md` |
| 1 | `/Users/janbjorge/.claude/plugins/cache/caveman/caveman/5.1.0/skills/surgical-patch/SKILL.md` |
| 1 | `/Users/janbjorge/.claude/plugins/cache/rekal/rekal-skills/e0e96ec7e620/skills/rekal-usage/SKILL.md` |

## Isolation leaks

`LEAK_MARKERS` in `bench/run.py` are `rekal`, `caveman`, and
`ponytail`. **[R]**
The check skips the init event.
It searches the rest of the transcript in lower case. **[R]**
18 tasks match. **[R]**
`bubbletea-f3d74b724c` and `gleam-7e623aa83d` do not match. **[R]**
Seven matching tasks have `non_tx_calls` 0.
The hit there is the word `caveman` in thinking text. **[R]**
Those tasks are `argo-helm-df489cde94`, `hono-28e8572cd2`,
`ohmyzsh-fab613bd93`, `pydantic-199b6ff8c1`,
`pydantic-7d5a754994`, `tinygrad-3cb786f447`, and
`tmux-377a810168`. **[R]**
`okhttp-b7910e4b4f` is the only transcript that contains
`rekal`. That task read `rekal-usage/SKILL.md`. **[R]**
`problems` is empty on every row. **[R]**

## Failures

No task run failed. **[R]**
`run1/summary.md` lists no failures. **[R]**
Every `failure` value in `results.jsonl` is null. **[R]**
Harness errors, timeouts, and budget stops are 0. **[R]**

## Limits

- One day, one run, 20 task runs. **[R]**
- The model flag is `cursor-grok-4.6-high`.
  The process is Cursor CLI (`agent -p`). **[R]**
- `research/bench/2026-12-11-ab` is a different runner,
  a different model, and two runs. **[R]**
- This file does not treat those runs as one A/B. **[R]**
