# Benchmarks

The edit notation of `tx` only helps if an agent can write it correctly.
The benchmark in `bench/` measures that: it gives an agent a real change
and checks whether the agent can make it with `tx` on the first try.
This page follows one run from the tasks to the result.
It stays in the repository, outside the public book.

## Real commits make the tasks

A benchmark is only fair when its tasks come from real work.
`bench/corpus.py` reads the repositories in `bench/corpus/sources.yml`
and keeps commits that a person wrote and that touch one to three text
files.
It drops bots, AI co-authors, reverts, lockfiles, changes over 60 lines,
and messages that quote the added code.
Only repositories with a permissive licence can be a source.

Each kept commit becomes a task folder under
`bench/corpus/tasks/<slug>/<short-sha>/`.
The folder holds the commit message, a `meta.yml` file, and the files
before and after the commit.
`select` and `extract` build the corpus.
`check` validates it offline:

```sh
uv run --script bench/corpus.py check
```

The data files use a strict YAML subset (`bench/strict_yaml.py`).
The reader refuses any text that the writer would spell another way, so a
file has one reading.

## An agent makes each change

`bench/run.py` copies the "before" files into a temporary workspace and
runs `tx init`.
It gives the agent the diff of the commit and one rule: use only the `tx`
CLI, then run `tx commit`.
The agent learns the notation from `tx --help` and `tx exec --help`.
The runner denies `cat`, `sed`, `git`, and the other common tools, so
`tx` is the only way to read or edit a file.

```sh
uv run --no-project --python 3.14 --script bench/run.py run \
  --sample 20 --repeat 2 --out /tmp/run
```

The default agent is `claude` with the `haiku` model.
Use `--runner`, `--model`, `--tasks`, `--per-repo`, and `--jobs` to
change the agent, the tasks, and the parallelism.
Run the same command again to resume, because the runner skips the rows
that `results.yml` already holds.

## The files decide the score

The runner never reads what the agent says.
It compares the workspace with the "after" files, and the task passes when
every file matches.
This gives two numbers.
The final pass rate counts every task that ends right.
The first-try rate counts only the tasks where the first `tx exec` call
was accepted, so it shows how often the notation works without a retry.

A run writes `results.yml`, one gzip transcript for each task, and
`summary.md` with the totals, the refusal texts, and the failures.
A failure has one class, such as `notation` or `wrong_result`.
Read `wrong_result` first.
In that case `tx` accepted the program and the files are still wrong.

## A replay tests a change without an agent

An agent run costs money and takes hours.
When you change the parser, `bench/replay.py` tests the change on the
saved transcripts instead:

```sh
uv run --no-project --python 3.14 --script bench/replay.py RUN_DIR \
  --out /tmp/replay.yml
```

It builds the current `tx` and replays the programs the agent wrote.
The summary shows the first-try rate in the run and with the new build.
It also lists the tasks that regressed, the programs that `tx` now
accepts with a wrong result (misread), and the first errors that remain.
The first two counts must be 0.
The last list shows what to fix next.

A replay cannot see a change to help text or error text, because the
agent never reads them again.
Test that kind of change with a new run on selected tasks.
A replay also repeats the agent's later retry, so a program that `tx` now
accepts can apply an edit twice and show a false `regressed`.
Replay the write calls one by one before you trust that result.

## Read a result with its limits

The largest run so far used the `haiku` model on 10,097 tasks and cost
about USD 58 (see the [summary][haiku-xl]).
It passed 97.3% of the tasks and 83.3% on the first try.
A replay of the same run against a later build raised the first-try rate
to 90.5%.
That figure comes from a replay, not from a new agent run.
Keep each run in `research/bench/<date>-<name>/` and compare runs only
when the task set and the model match.

A pass shows that the files match the real commit.
The change can still be poor.
Mode A gives the agent the diff, so it cannot show how well an agent finds
the change itself.
A model may have seen the commits in its training data, so prefer tasks
that are newer than its cutoff.
A sample of 40 tasks is too small to see a one-point change, so use the
replay for rules and a large run for a final check.

## Other tools

`bench/run_ab.py` compares `tx` with native file editing, and
`bench/study_api.py` counts the tokens that the CLI prints on fixed
tasks.
The mock runner of `run_ab.py` counts bytes divided by four and uses
workflows that are not the best ones `tx` allows, so do not quote its
savings as model cost.
`bench/shapes.py` counts the edit shapes in the corpus, and
`bench/latency.py` times the `tx` commands.
`just bench`, `just bench-api`, and `just bench-test` run these scripts.
`just check` does not run the benchmark tests.

[haiku-xl]: https://github.com/janbjorge/tx/blob/main/research/bench/2026-12-13-haiku-xl-350b8d1/summary.md
