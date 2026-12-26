# Where coding agents spend tokens, and where their tools fail

Status: 2026-12-26. This note records evidence and makes no decision.

Tags: **R** is measured or read at the source, **U** is unverified, **I** is
inferred.

## Short answer

- **[R]** To find and read text costs 47% of the money in the median agent. To
  edit costs 8%. To test and build costs 5%.
- **[R]** Edits are the calls that fail. The median agent has trouble in 10.5%
  of its edit steps, against 0.6% of its reads.
- **[R]** The tool decides that rate, more than the model. Claude Fable 5
  fails 3% of its edits in Claude Code and 36% in a shell scaffold, on the
  same tasks.
- **[R]** 15% of the money pays for lines that the agent already had in its
  context.

## Data

| Set | Used here | License | Why |
| --- | --- | --- | --- |
| [SWE-rebench leaderboard][lb] | 41 configurations, 2 task sets | CC BY 4.0 | Many models on the same tasks, with pass or fail |
| [Longtail-SWE][lt] | 11 configurations, hard tasks | CC BY 4.0 | Long sessions of recent models |
| [Real pi sessions][pi] | 1,292 sessions | mixed | People at work, not a benchmark |
| [Trace Commons][tc] | 28 Claude Code sessions | CC BY 4.0 | People at work, small |

- **[R]** The main tables use 29,205 sessions, 52 agent configurations, 423
  tasks and 2,284,103 calls. All of them use the `swelike` scaffolds.
- **[R]** Claude Code, pi and Trace Commons are a cross-check. Their system
  prompts are not in the data, so their total cost is not known.
- **[R]** Codex, Cursor and Junie runs are out. Their files do not show the
  text that the model saw.
- **[R]** [SWE-chat][sc] has 2 million calls of real users. It needs a login
  and an accepted form, so this study does not use it.

## Method

One row is one step of a call. A shell command with several steps gives
several rows. The rows share the written tokens by length and the output
evenly.

```text
cost of a call = 5 x written + 1.25 x (written + output)
               + 0.1 x (written + output) x turns that follow
```

The unit is one fresh input token. The last term is the cached context that
each later turn reads again. Shares are the median over configurations, so no
agent dominates.

"Trouble" means that a tool refused the call, or a path or command was
missing, or the shell could not parse the call, or it timed out. A failed test
is not trouble. A search with no hit is not trouble.

### Checks

- **[R]** Four Opus configurations have a billed cost. The model gives 1.02 to
  1.07 times the bill, with a correlation above 0.99.
- **[R]** For the GPT configurations, the modelled input is 0.87 to 1.11 times
  the reported input.
- **[R]** With three sets of cache prices, the read share is 31% to 37%. With
  no cache it is 42%. The edit share stays at 8%.
- **[R]** In a hand check of 45 random calls, 6 labels were wrong or
  debatable. All were on the border between edit, build, probe script and
  other.

## Distribution

### Cost by kind of work

| Kind | Median | Configurations that solve 60% or more | 10th to 90th percentile |
| --- | ---: | ---: | ---: |
| Find and read | 47.0% | 51.1% | 35% to 54% |
| No tool: prompt, prose, reasoning | 23.1% | 19.6% | 14% to 35% |
| Probe scripts | 10.5% | 7.3% | 4% to 19% |
| Edit | 8.4% | 9.0% | 5% to 15% |
| Test and build | 5.0% | 4.3% | 3% to 9% |
| Git | 2.4% | 3.8% | 1% to 4% |
| Other | 1.0% | 1.1% | 0% to 2% |

- **[R]** 15 configurations solve 60% or more. All shares above are **[R]**.
- **[R]** Reads alone take 43% of the tool cost. In Claude Code it is 53%, and
  in the real pi sessions 50%.
- **[R]** Trace Commons is different: edits take 46% there. It has 28
  sessions.
- **[R]** 58% of the money pays to read old context again on each turn. First
  sends take 18% and output takes 22%.
- **[I]** Probe scripts are high because the scaffold tells the agent to write
  one. In Claude Code they are 5% of the tool cost.

### Size of one tool output

```text
   tokens  share of outputs              share of output cost
    empty  ####                   5%                          0%
     1-63  ##################    23%   #                      1%
   64-127  ########              10%   #                      1%
  128-255  ##########            13%   ###                    4%
  256-511  ###########           14%   ######                 8%
 512-1023  ###########           14%   ##############        17%
1024-2047  ##########            12%   ###################   24%
2048-4095  ####                   5%   ############          15%
4096-8191  ##                     2%   ###########           13%
    8192+  #                      1%   #############         17%
```

- **[R]** Outputs of 2,048 tokens or more are 9% of the outputs and 46% of
  their cost. Reads are the largest part.
- **[R]** The median read has 626 tokens. The 90th percentile is 2,070 and the
  99th is 8,799.

## Hot-spots

Each share is the most that a perfect fix can save. The rows overlap, so do
not add them.

| Hot-spot | Median | Solve 60% or more |
| --- | ---: | ---: |
| Output past the first 1,000 tokens of a call | 20.5% | 24.8% |
| ... in find and read calls only | 14.7% | 20.8% |
| ... in test, build and probe calls only | 3.3% | 2.7% |
| A find or read turn right after another one | 16.8% | 15.3% |
| Lines that the agent already saw | 15.1% | 14.8% |
| ... in reads only | 7.6% | 7.8% |
| All text that edits write | 5.5% | 6.9% |
| ... text retyped from an earlier output | 1.6% | 1.8% |
| A read turn right after a search turn | 4.3% | 3.0% |
| Turns with trouble | 4.0% | 5.0% |

- **[R]** 48% of all turns only find or read. 34% of all turns do so right
  after another such turn.
- **[R]** 31% of the read text repeats lines from an earlier output. 61% of
  that cost comes before the first edit, and 13% right after an edit.
- **[I]** Most repeats are thus overlapping looks, not checks of an edit.
- **[R]** Opus 5.5 repeats 14% of its read text and solves the most hard
  tasks. The other ten models on those tasks repeat 23% to 39%.
- **[R]** The median agent asks for two or more ranges in 1.2% of its reads.
  GPT-5.4 does so in 28%, and Opus 5.5 in 18%.

## Where agents struggle

| Way to edit | Share of edits | Failed | Written tokens, median | Retyped |
| --- | ---: | ---: | ---: | ---: |
| Script | 42% | 7.4% | 299 | 23% |
| Line range tool | 22% | 12.1% | 115 | 50% |
| Whole file | 14% | 3.1% | 342 | 28% |
| Sed -i | 12% | 1.7% | 50 | 5% |
| Replace tool | 9% | 41.8% | 191 | 60% |

"Failed" counts calls that only edit. "Retyped" is the share of the written
text that copies lines from an earlier output.

- **[R]** The replace tool of the scaffold searches only the open window. That
  alone refuses 33% of the replace calls. The text is absent from the file in
  only 1.9% of them.
- **[I]** Models thus quote text well. The hidden state of the tool makes them
  fail.
- **[R]** These refusals return exit code 0. A count of exit codes misses
  them.
- **[R]** `sed -i` prints nothing when no line matches. Its real failure rate
  is not visible here.
- **[R]** Agents call programs that the image does not have: `python3`, `rg`,
  `file`, `ruff` and `apply_patch`.

| Model, same tasks | Harness | Edits that fail | Read text repeated | Solved |
| --- | --- | ---: | ---: | ---: |
| claude-fable-5 | claude-code | 3.0% | 9% | 60% |
| claude-fable-5 | swelike | 35.6% | 29% | 65% |
| claude-opus-4.7 | claude-code | 2.6% | 18% | 60% |
| claude-opus-4.7 | swelike-py | 17.4% | 33% | 53% |
| claude-opus-4.8 | claude-code | 2.4% | 11% | 58% |
| claude-opus-4.8 | swelike-py | 19.6% | 31% | 54% |

- **[R]** Real pi sessions fail 3.0% of the edits, near the Claude Code rate
  of 2.7%.
- **[R]** Trouble does not separate solved from failed runs. In 2,050 pairs of
  the same agent and task, the failed runs cost 0.97 times the solved ones.
- **[I]** Better tools make the work cheaper. This data does not show that
  they solve more tasks.

## What other studies say

- **[R]** [SWE-Pruner][pruner] gives reads 76.1% of the tokens for Claude
  Sonnet 4.5 and 67.5% for GLM-4.6. Its reads include `grep`.
- **[R]** [CORVUS][corvus] found that 26% of the file reads of Claude Sonnet 4
  were duplicates. Without stale copies, input fell by 9% to 50%.
- **[R]** [Token Reduction Is Not Cost Reduction][notcost] cut tool output by
  38.4%, and the bill rose by 6.8%. The agents used more turns.
- **[R]** [The Hidden Costs of Forgetting][forget] deleted old outputs in 42
  setups. None was cheaper with cache prices. Agents fetched deleted text
  again.
- **[I]** A tool can thus avoid a repeat before it enters the context. To
  remove text later breaks the cache.

## Limits

- The main tables come from one family of scaffolds. The cross-check has the
  same order for reads, but not the same numbers.
- Claude Code adds a large fixed prompt that this data does not show. All tool
  shares are smaller there, mostly in short sessions.
- Token counts use `o200k_base`. Claude counts about twice as many, so compare
  shares and not totals.
- "Already saw" compares whole lines of 16 characters or more. A repeat can
  still help the model, so the saving is an upper limit.
- No `tx` session is in this data.

## Reproduce

Put the four sets in `transcripts/leaderboard`, `longtail`, `pi` and
`commons`. Git ignores `transcripts/`.

```bash
uv run --no-project --python 3.13 --with pyarrow,tiktoken \
  python -I extract.py transcripts
uv run --no-project --python 3.13 --with duckdb \
  python -I analyse.py transcripts results.json
```

`python3 extract.py --check` tests the command classes and the turn count.
[results.json](results.json) holds every table.

[lb]: https://huggingface.co/datasets/nebius/SWE-rebench-leaderboard-trajectories
[lt]: https://huggingface.co/datasets/nebius/Longtail-SWE-trajectories
[pi]: https://huggingface.co/datasets/MaxDevv/real-pi-coding-agent-traces-sessions
[tc]: https://huggingface.co/datasets/trace-commons/agent-traces
[sc]: https://huggingface.co/datasets/SALT-NLP/SWE-chat
[pruner]: https://arxiv.org/abs/2601.16746
[corvus]: https://arxiv.org/abs/2607.22711
[notcost]: https://arxiv.org/abs/2607.12161
[forget]: https://arxiv.org/abs/2610.35496
