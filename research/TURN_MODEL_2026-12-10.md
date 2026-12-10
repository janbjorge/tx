# Turn cost model for edit programs

This note records the cost model behind the `tx exec` notation.
It is a model, not a measurement. No language model ran these tasks.
It records evidence and makes no architectural decision.

## Inputs

- **[R]** Better use of existing commands cut CLI transcript tokens from
  1,675 to 1,080 (35.5%) across three tasks.
  See the [edit API benchmark](API_BENCHMARK_2026-12-10.md).
- **[R]** A complete `tx` workflow uses 42 to 100 ms of tool time.
  Wall time is therefore model time.
- **[R]** In 309 committed `tx` transactions of this workspace, 2% are a
  rename, 1% are a move, and 0.3% are a repeated insert.
  The median change adds 2 lines and removes 1.
  See [the task corpus](TASK_CORPUS_2026-12-10.md).
- **[U]** A custom edit grammar had 0% first-call success on untrained
  models. See [edit interfaces](EDIT_INTERFACES.md), section 3.

## The model

A turn is one model call.
Each turn reads the full context again, then writes a command.

```text
cost per turn = 0.1 x context
              + 1.25 x new tool output
              + 5 x tokens written
```

- **[U]** The price ratios are assumptions. No price list confirms them.
- **[I]** The model uses 20,000 context tokens and 150 reasoning tokens
  for each turn. Request and response sizes come from the benchmark.

## Results for the three benchmark tasks

| Style | Turns | Cost | Against A |
| --- | ---: | ---: | ---: |
| A: one command for each turn | 14 | 43,597 | 100% |
| B: chain independent commands | 7 | 21,829 | 50% |
| C: also collapse dependent steps | 4 | 12,439 | 29% |

A dependent step needs the previous result but no decision.
An example is `find`, then `peek` on the line that `find` returned.

- **[I]** The number of model turns controls cost and speed.
- **[I]** From 5,000 to 60,000 context tokens, B stays at 50% to 55%.
  C stays at 28% to 33%.
- **[I]** The 35.5% transcript saving is worth 0.3 to 1.1 turns.

## Results for batch forms

| Task | Form | Turns | Request tokens | Cost |
| --- | --- | ---: | ---: | ---: |
| Move and import fix | JSON batch | 2 | 108 | 6,574 |
| Move and import fix | JSON with pattern targets | 1 | 80 | 3,150 |
| Move and import fix | Text with pattern targets | 1 | 47 | 2,985 |
| 12 repeated inserts | JSON batch | 2 | 446 | 8,180 |
| 12 repeated inserts | JSON with `each` | 1 | 60 | 3,050 |
| 12 repeated inserts | Text with `each` | 1 | 38 | 2,940 |

- **[I]** Targets that a text line locates save 52% to 63%.
  They remove the read turn that a line number needs.
- **[I]** The text syntax adds 4% to 5% to that saving.
- **[I]** An edit program saves nothing when the model must read text to
  decide the change. A function correction needs two turns with any
  interface.
- **[U]** The two pattern forms did not exist when the model ran, and no
  model wrote them. The `find` output for the repeated task is an
  estimate. Version 0 of the notation has no `each`.

## Request size of version 0

Counts use `o200k_base` and include the heredoc lines.
The other column counts the single-edit commands that the owner removed
on 2026-12-10. No model wrote these programs.

| Task | Removed command | Version 0 |
| --- | ---: | ---: |
| Move and import fix | 108, after a read turn | 80 |
| Rename in three files | 21 | 43 |
| Function correction after a read | 91 | 110 |
| Scoped substitution | Not measured | 45 |

- **[U]** The repository does not contain the script for these counts.
- **[I]** Version 0 is 19 to 22 tokens longer where no read turn goes
  away. That is about 4% of one turn. The gain is the removed read turn.

## Limits

- The model ran in a shell session. The repository does not contain a
  script for it.
- No agent trial tested the model. The owner adopted the notation on
  2026-12-10 without one (ADR-0011).
- The task corpus predicts a tie or a small loss on common edits, because
  most edits need a read with each tool.
