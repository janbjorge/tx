# How we evaluate tx

We test `tx` the way an agent meets it. We hand an agent a real code
change and check whether it can make that change with `tx` alone.

## Where the tasks come from

A fair test needs tasks that nobody wrote for `tx`.
`bench/corpus.py` takes them from the history of open source projects with
a permissive licence, such as Rails, Ruff, Tokio, and Spring Boot.
It keeps commits that a person wrote and that touch one to three text
files.
It drops bots, AI co-authors, reverts, lockfiles, large changes, and
messages that already quote the added code.

Each kept commit becomes a task with the commit message and the files
before and after the commit.
The corpus is in `bench/corpus/tasks/`, and `bench/corpus.py check`
validates it offline.

## How a task is scored

`bench/run.py` copies the "before" files into a fresh workspace and gives
the agent the diff of the commit.
The agent learns `tx` from its own help text, and the runner lets it use
no other tool to read or edit a file.
The runner then compares the workspace with the "after" files.
It does not read what the agent says, so a task passes only when every
file is right.

The run reports two numbers.
The final pass rate counts every task that ends right.
The first-try rate counts the tasks where the first edit program was
accepted. It shows how often the notation works without a retry.

## What we measured

The largest run used the `haiku` model on 10,097 tasks from 35
repositories.
It passed 97% of them and passed 83% on the first try.
The [run summary][haiku-xl] lists the results by repository and file type,
and the refusal texts that agents hit most.
Those refusals tell us which notation rules to change next.

We then check each change against the saved run.
`bench/replay.py` replays the saved programs against the current build and
reports every task that now works, and every task that now breaks.
A change ships only when the broken count is 0.

## What the numbers do not show

A pass shows only that the files match the real commit.
It does not judge the quality of the change.
The agent gets the diff, so the test measures the edit language and not
how well an agent finds the change.
A model may have seen the commits in training, so newer commits are a
safer test.
The large run used one model, so we do not claim that the rates hold for
another.

## Run it yourself

You need `uv` and a built `tx`.
These commands check the corpus, run 20 tasks twice, and replay the run:

```sh
uv run --script bench/corpus.py check
uv run --no-project --python 3.14 --script bench/run.py run \
  --sample 20 --repeat 2 --out /tmp/run
uv run --no-project --python 3.14 --script bench/replay.py /tmp/run \
  --out /tmp/replay.yml
```

The run needs the `claude` CLI for the default runner.
Use `--model` and `--runner` to test another agent, for example
`--runner pi --model deepseek-flash` to drive the run with pi.
Run the same command again to resume an interrupted run.

[haiku-xl]: https://github.com/janbjorge/tx/blob/main/research/bench/2026-12-13-haiku-xl-350b8d1/summary.md
