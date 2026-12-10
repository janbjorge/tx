# Plan: prove an edit-program interface for tx

Status: draft, 2026-12-10.

This file is a working plan.
Decisions move to `docs/adr/`. Findings move to `research/`.

## Goal

Find out if `tx` has a right to live as an edit tool for agents.
The test is cost and correctness against native editing.
Native editing means `rg` plus the edit tool of the host.
A win against today's `tx` alone does not pass the test.

The proposed end state is one entry point, `tx exec <program>`.
A program describes several changes, or one repeated change, in one call.
It replaces the edit subcommands.
Breaking changes are acceptable because `tx` is pre-alpha.

## North star

The Zen of Python, by Tim Peters, guides each design decision.
If a design rule and this text disagree, this text is correct.

```text
Beautiful is better than ugly.
Explicit is better than implicit.
Simple is better than complex.
Complex is better than complicated.
Flat is better than nested.
Sparse is better than dense.
Readability counts.
Special cases aren't special enough to break the rules.
Although practicality beats purity.
Errors should never pass silently.
Unless explicitly silenced.
In the face of ambiguity, refuse the temptation to guess.
There should be one-- and preferably only one --obvious way to do it.
Although that way may not be obvious at first unless you're Dutch.
Now is better than never.
Although never is often better than *right* now.
If the implementation is hard to explain, it's a bad idea.
If the implementation is easy to explain, it may be a good idea.
Namespaces are one honking great idea -- let's do more of those!
```

These lines change the design:

| Line | Effect on the notation |
| --- | --- |
| Explicit is better than implicit. | Each statement names its file. No clause has a default. |
| Flat is better than nested. | One brace level only. A statement cannot contain a statement. |
| Sparse is better than dense. | Full words win over short symbols. |
| Errors should never pass silently. | A zero match is an error. A named file that tx cannot read is an error. |
| Unless explicitly silenced. | v0 has no form that silences an error. |
| Refuse the temptation to guess. | Several matches reject the statement. Anchor snapping is in doubt. |
| One obvious way to do it. | One spelling, one clause order, and one layout exist. |
| Practicality beats purity. | Phase 4 measures each strict rule. A rule that costs too much goes. |
| Hard to explain is a bad idea. | The specification explains each statement in one short paragraph. |
| Never is often better than right now. | Paper work comes before the runtime. Each phase has a gate. |

Sparse notation is affordable. In the model, the shorter text syntax
saved only 4% to 5% of cost. Turns control the remaining cost.

## What we know

Each item states how we know it.

- Measured: better use of existing commands cut CLI transcript tokens
  from 1,675 to 1,080 (35.5%) across three tasks. No model ran them.
  See [the API benchmark](research/API_BENCHMARK_2026-12-10.md).
- Measured: a complete `tx` workflow uses 42 to 100 ms of tool time.
  Wall time is therefore model time.
- Modelled: the number of model turns controls cost and speed.
  The table below shows the result.
- Modelled: the 35.5% transcript saving is worth 0.3 to 1.1 turns.
  The earlier benchmark measured the small term.
- Cited: a custom edit grammar had 0% first-call success on untrained
  models. See [edit interfaces](research/EDIT_INTERFACES.md), section 3.
- Measured: in 309 committed `tx` transactions of this workspace, 2%
  are a rename, 1% are a move, and 0.3% are a repeated insert.
  The median change adds 2 lines and removes 1.
  See [the corpus](corpus.md).

### The turn model

A turn is one model call.
Each turn reads the full context again, then writes a command.

```text
cost per turn = 0.1 x context
              + 1.25 x new tool output
              + 5 x tokens written
```

The price ratios are assumptions. No current model price list confirms
them. The model uses 20,000 context tokens and 150 reasoning tokens for
each turn. Request and response sizes come from the benchmark.

| Style for the three tasks | Turns | Cost | Against A |
| --- | ---: | ---: | ---: |
| A: one command for each turn | 14 | 43,597 | 100% |
| B: chain independent commands | 7 | 21,829 | 50% |
| C: also collapse dependent steps | 4 | 12,439 | 29% |

A dependent step needs the previous result but no decision.
An example is `find`, then `peek` on the line that `find` returned.
From 5,000 to 60,000 context tokens, B stays at 50% to 55%.
C stays at 28% to 33%.

### Batch forms

| Task | Form | Turns | Request tokens | Cost |
| --- | --- | ---: | ---: | ---: |
| Move and import fix | JSON batch today | 2 | 108 | 6,574 |
| Move and import fix | JSON with pattern targets | 1 | 80 | 3,150 |
| Move and import fix | Text with pattern targets | 1 | 47 | 2,985 |
| 12 repeated inserts | JSON batch today | 2 | 446 | 8,180 |
| 12 repeated inserts | JSON with `each` | 1 | 60 | 3,050 |
| 12 repeated inserts | Text with `each` | 1 | 38 | 2,940 |

The new semantics save 52% to 63%. The text syntax adds 4% to 5%.
The two new forms do not exist, and no model wrote them.
The `find` output for the repeated task is an estimate.

The model ran in a shell session. The repository does not contain it.
Phase 3 saves it as a script.

## Hypothesis

An edit program saves turns in two cases.

1. The next step needs a previous result but no decision.
2. One change repeats at many targets.

It saves nothing when the model must read text to decide the change.
A function correction needs two turns with any interface.

A program must use pattern targets. Line numbers need a read first, and
that read is the turn we want to remove.

## Gaps in today's tx

These items come from the code.

- `sub` accepts only a regular expression. The replacement expands `$`
  captures. No literal mode exists.
- `sub` changes text inside a line. It cannot add or remove lines.
- A block target needs a line number (`indent:144`). No pattern form
  exists.
- `sub` accepts a line span, not a block.
- Only `sub` has a count check (`--expect`).
- No position means "end of file".
- No copy operation exists. New files need a disk entry first.
- `find` counts one hit for each line. `sub` counts each match.
  A count from `find` output can be incorrect for `sub`.
- `find` skips large and binary files without a message.
- `find`, `peek`, and edit results have no JSON form.
- The six edit commands already build the same batch request.

## Scope

The first notation is v0. It holds proven needs only.
A need is proven if a measured task uses it, or if today's edit
commands have it. Targets that a text line locates are also in v0.
They are the hypothesis under test.

v0 includes these items:

- The five edit operations of today's `tx`.
- Numbered spans with a version and two anchors.
- One line or one block that a text line locates, and an end-of-file
  position.
- A count check on substitutions.
- Multi-line text without escapes.

v0 excludes these items until a corpus task proves the need:

- `each`, which applies one statement to every located target.
- A substitution without a known count.
- Literal substitution, and a regular expression that locates a line.
- New files, copy, and a block together with the lines above it.

The notation excludes these items in each version:

- Variables, functions, conditions, and general loops.
- Selectors that need a language parser (ADR-0002).
- Disk writes before `tx commit` (ADR-0005).
- Semantic rename and atomic disk commits across files.

These commands stay: `commit`, `undo`, `diff`, `status`, `log`, `agents`,
`stats`, `export`, `reload`, `watch`, `open`, `shutdown`, and `hook`.
Phase 2 decides if `find` and `peek` stay as commands.

## Design rules

Agents write the notation. A human must be able to read it after some
practice. Each decision in phase 2 obeys these rules.

1. One meaning. Each valid program has exactly one meaning.
   The first word of a line gives its role.
2. One spelling. Each construct has exactly one form.
   Aliases, abbreviations, and optional keywords do not exist.
3. Fixed order. The clauses of a statement have one order.
4. Required or forbidden. No clause is optional.
   A statement kind requires a clause or rejects it.
5. No hidden state. Each statement names its file.
   A cursor, a current file, or a current selection does not exist.
6. No guesses. A target with zero matches is an error.
   A target with several matches is an error.
7. Flat and exact. A statement is one brace group. Each line in the
   group gives one fact. Statements do not nest. The notation fixes
   indentation and token spacing.
8. Words for operations. Symbols only delimit statements and text.
   Single-letter commands do not exist.
9. Raw text. Text bodies and literal text have no escape sequences.
10. Useful rejection. An error gives the line, the rule, and the
    accepted form.

One test proves rules 2, 3, 4, and 7. The parser accepts a program only
if a canonical printer reproduces it byte for byte.

The rules control spelling. They do not control the choices of an agent.
An agent can select a different pattern for the same target.
An agent can write one `sub` for each file where one `sub` with
several files is sufficient.

Strict rules can reject more first programs. Each rejection costs one
turn. Phase 4 measures this cost for each rule.

## Decision on 2026-12-10

The owner decided to build the v0 runtime now, before phases 3 and 4.
The reason is a bet. If many agents use `tx`, later models learn the
notation in training, and the teaching cost goes away.

The cost evidence in [the corpus](corpus.md) does not support the
notation today. The bet accepts that.
Phases 3, 4, and 6 stay as measurements. They no longer block phase 5.

## Phases

Each phase has a gate. A failed gate stops the work or sends it back one
phase. The thresholds are proposals. Freeze them before the phase starts.

### Phase 1: task corpus

Write about 12 tasks as plain descriptions with fixtures and verification
commands. Include the three existing fixtures. Add these kinds:

- One-line changes, where native tools must win or tie.
- Text with `$`, backslashes, quotes, and regex punctuation.
- The same text in different blocks.
- Repeated edits that add or remove lines.
- Changes across many files.
- Missing targets and duplicate targets.
- A change that needs a decision after a read.

Gate: the corpus represents work that agents do frequently.

Status: [the draft corpus](corpus.md) has 13 tasks. It waits for the
gate. The fixtures for the new tasks do not exist.

### Phase 2: notation on paper

Write each task by hand in a draft notation. Change the notation until it
can express all tasks. Record a decision for each of these questions:

1. How does multi-line text sit in a program without escapes?
2. Which target forms exist?
3. Which statements carry a version? What protects an edit without one?
4. Must a target be unique by default? How does a program state a count?
5. Do all targets resolve against the content before the program starts?
6. Are reads and `commit` statements, or do they stay as commands?
7. What does a failure return, so that one more turn can repair it?

[Notation v0](notation.md) is the start point, not a decision:

```text
tx exec <<'TX'
move {
  file pipeline.py
  block indent
  where|def parse_kv_pairs(
  to file parsers.py
  to after last line
}

sub {
  file pipeline.py
  all lines
  find|^(from parsers import .*)$
  with|$1, parse_kv_pairs
  expect 1
}
TX
```

Output: a short specification and one program for each task.

Gate: the notation expresses every task and obeys the design rules.
The specification explains each statement in one short paragraph.
Each question has an answer.

### Phase 3: comparison on paper

Write each task in three forms:

- Efficient native editing, with narrow reads and parallel calls.
- The best workflow with today's `tx`.
- The notation.

Count tokens with the tokenizer setup in `bench/study_api.py`.
Apply the turn model. Save the model as a script in `bench/`.
Report two totals: one with equal weights, and one with the measured
shares of the corpus as weights.

Gate (proposed): the notation needs no more turns than native editing on
each task. Its modelled cost is at least 20% lower across the corpus.

### Phase 4: validity probe

Write a parser only. Give models the short specification. Ask for programs
for the corpus tasks and for tasks that the specification does not show.
Record the first-attempt valid rate and the design rule that each
rejected program broke.

Gate (proposed): at least 90% of first programs are valid on each model.

### Phase 5: runtime

Status: built on 2026-12-10. `tx exec` works with the debug binary, and
`just check` passes. The installed `tx` does not have it until
`just install` runs. The corpus fixtures do not exist, so the second half
of the gate is open. [ADR-0011](docs/adr/0011-edit-programs-use-a-strict-notation.md)
records the decision.

- Put the parser in `tx-lang`, a new crate with no dependencies. It must
  stay pure (ADR-0006).
- Resolve targets in `tx-app` when the daemon stages the program.
  This makes the checks and the staging one atomic step.
- Expect no new crate. `tx-app` already uses `regex`.
- Add positive, negative, and concurrency tests.
- Add a property test: parse, print, and compare with the input.
- Keep the old edit commands during this phase. Changed on 2026-12-10:
  the owner removed five of them after the runtime worked.

Gate: `just check` passes, and each corpus program gives the expected
file content.

### Phase 6: agent trials

Run three arms on the corpus: native, today's `tx`, and `tx exec`.
`bench/run_ab.py` has `claude` and `agent` runners that report turns and
usage. It needs a third arm and the new fixtures.

Record these values for each run:

- Correct completion and unintended changes.
- Turns and billed usage.
- First-attempt failures and retries.

Gate (proposed): cost for each correct task is at least 20% lower than
native. The correct-completion rate is not lower.

### Phase 7: adopt or stop

If phase 6 passes:

- Remove the edit subcommands. Done early: the owner removed `replace`,
  `insert`, `delete`, `move`, and `sub` on 2026-12-10. `batch` stays for
  scripts.
- Revise ADR-0004. It lists the commands and rejects a new DSL.
- Revise ADR-0002 for the new target kinds.
- Update the skill, the hook message in `crates/tx-cli/src/hook.rs`,
  and the 13 markdown files that name the commands.

If phase 6 fails:

- Record the findings in `research/`.
- Keep the semantics that helped as command options.
- Drop the notation.

## Limits that stay

- A commit is atomic for each file, not across files.
- A substitution is text. It does not resolve symbols.
- An edit without a version resolves against current content.
  The pattern and the count are its protection.
- Builds and tests read disk, not staged text.

## Open questions

- Does a workspace with more code show more renames, moves, and
  repeated inserts than the 3% in this log?
- Do agents already chain commands? The skill does not teach it.
- Does anchor snapping stay? ADR-0002 moves a missed anchor to a unique
  match within two lines. This conflicts with design rule 6.
  The cited cost of a rejected first edit is 1.2x to 1.8x.
- Which models and how many runs does the budget allow?
- Can the harness run Claude Code Mode? The `claude -p` runner is not
  validated for it.
