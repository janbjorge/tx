# How we evaluate tx

We give an agent a real code change and check that it can make the
change with `tx` alone.

## How a task is scored

`bench/corpus.py` mines commits from permissively licensed projects such
as Rails and Tokio. It keeps human commits that touch
one to three text files. Each commit becomes a task.

`bench/run.py` gives the agent the commit diff and a workspace with the
"before" files. The agent learns `tx` from its help text and has no other
file tool. The runner compares the workspace with the "after" files. A
task passes only when every file matches.

The run reports two rates. Final pass counts tasks that end with the
correct files. First try counts tasks that pass without a retry.

## What we measured

These runs of 2026-12-23 use the current notation:

| Model | Random tasks | Final pass | First try |
| --- | --- | --- | --- |
| Haiku 5.5 | 1,000 | 98.6% | 89.9% |
| Sonnet 5.6 | 200 | 99.5% | 96.5% |

Haiku with an older notation had 97.1% and 83.8% on the same 1,000 tasks.
The two models ran on different tasks, and Sonnet ran on a slightly newer
build. The [run notes][call-runs] have the method and the refusals.

The largest run used Haiku and that older notation on all 10,097 tasks from
35 repositories. It passed 97%, and 83% on the first try. The
[run summary][haiku-xl] lists results by repository and file type.

`bench/replay.py` replays the saved programs of a run against a new build.
It shows which tasks a change breaks, with no model calls. It cannot replay
runs on an older notation.

## What the numbers do not show

A pass shows only that the files match the real commit. The agent gets
the diff, so the test measures the edit language. It does not measure
how well an agent finds the change. Both models are from one company, and
they may have seen older commits.

## Run it yourself

You need `uv`, a built `tx`, and the `claude` CLI.

```sh
uv run --no-project --python 3.14 --script bench/run.py run \
  --sample 20 --repeat 2 --out /tmp/run
uv run --no-project --python 3.14 --script bench/replay.py /tmp/run \
  --out /tmp/replay.yml
```

Use `--model` and `--runner` to test another agent.

[call-runs]: https://github.com/janbjorge/tx/blob/main/research/bench/2026-12-23-xl-call/README.md
[haiku-xl]: https://github.com/janbjorge/tx/blob/main/research/bench/2026-12-13-haiku-xl-350b8d1/summary.md
