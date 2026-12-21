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

The largest run used `haiku` on 10,097 tasks from 35 repositories.
It passed 97%, and 83% on the first try. The [run summary][haiku-xl]
lists results by repository and file type.

`bench/replay.py` replays saved programs against the current build. A
change ships only when it breaks 0 tasks.

## What the numbers do not show

A pass shows only that the files match the real commit. The agent gets
the diff, so the test measures the edit language. It does not measure
how well an agent finds the change. The large run used one model. That
model may have seen older commits.

## Run it yourself

You need `uv`, a built `tx`, and the `claude` CLI.

```sh
uv run --no-project --python 3.14 --script bench/run.py run \
  --sample 20 --repeat 2 --out /tmp/run
uv run --no-project --python 3.14 --script bench/replay.py /tmp/run \
  --out /tmp/replay.yml
```

Use `--model` and `--runner` to test another agent.

[haiku-xl]: https://github.com/janbjorge/tx/blob/main/research/bench/2026-12-13-haiku-xl-350b8d1/summary.md
