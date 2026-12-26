# tx: research notes

`tx` is a file-agnostic transactional file editor for coding agents and
humans. The name stands for transaction: every edit stages in memory as
an atomic, reversible unit before touching disk.

## The idea (jb, 2026-12-09)

- Agents need a fast, low-token file editor cleaner than `str_replace`
  and safer than `sed`.
- Works across programmatic formats (JSON, YAML, Python, Rust, SQL,
  Markdown) without embedding AST parsers.
- Lets humans observe live agent focus and diffs in real time, and
  supports concurrent subagents safely.
- Exports clean Git patch tarballs or commits atomically to disk.
- Written in Rust.

## Where the design went

Research started from Vim-motion editors for agents. Empirical
benchmarks showed that raw keystroke chains fail because LLMs lack
visual feedback and miscount cursor offsets (`7j`), while `str_replace`
wastes output tokens quoting verbatim `old_string` and bare line ranges
silently break 20% of large edits. Verified line spans (line range plus
short boundary checksums) plus universal zero-AST block selectors
(`indent`, `brace`, `bracket`, `paren`, `para`) give the token win
without parser bloat or silent corruption. A local daemon with
`LineDelta` rebasing solves 100-agent concurrency without Git worktree
explosion or CRDT complexity. `docs/adr/` holds the settled decisions.

## Files

- [EDIT_INTERFACES.md](EDIT_INTERFACES.md): empirical benchmarks on LLM
  edit formats (`str_replace`, `apply_patch`, `hashline`, line ranges,
  verified selection, AST edits, and Vim keyhole editing). Gives
  findings and makes no decision.
- [ALTERNATIVES.md](ALTERNATIVES.md): survey of existing tools across
  agent editors, structural CLIs, live watch TUIs, and multi-agent
  version control (`mina`, `djinnvim`, `ast-grep`, `serena`, `sideye`,
  `teep`, `hunk`, Zed `DeltaDB`). Gives findings and makes no decision.
- [Edit API benchmark](API_BENCHMARK_2026-12-10.md): verified CLI
  transcript costs for existing workflows and projected API changes.
- [Turn cost model](TURN_MODEL_2026-12-10.md): the modelled cost of an
  edit workflow as a function of model turns. It is the reasoning behind
  targets that a text line locates. No agent trial tested it.
- [Task corpus](TASK_CORPUS_2026-12-10.md): what 309 committed `tx`
  transactions of this workspace change, and 13 tasks for a trial of the
  notation. The trial did not run.
- [Edit bypass scan](BYPASS_SCAN_2026-12-10.md): what 5,623 scripts
  changed when agents edited files outside `tx`. It is the evidence for
  `region`.
- [Token hot-spots](bench/2026-12-26-tool-tokens/README.md): where coding
  agents spend tokens and where their tools fail, from public sessions of
  52 agent configurations.
- [Range notation](bench/2026-12-26-range-notation/README.md): how models
  write the lines of a file on their own, from the same sessions. It is the
  evidence for `a.rs:1-9,40-80`.
- [Batch gate](bench/2026-12-26-batch-gate/README.md): Haiku runs before and
  after `tx peek` takes many places in one call. Calls fall by 27.7%.
- [Call notation trials](CALL_NOTATION_2026-12-22.md): Haiku and Sonnet runs
  that compare the pipe notation with a form that looks like Python.
- [AGENT_NOTATIONS.md](AGENT_NOTATIONS.md): findings on how language
  models write a new notation: teaching cost, compact formats, strict
  checks, code for composition, and edit tools that address text.
- [Latency baseline](DAEMONLESS_LATENCY_2026-12-11.md): p50 and p95 of
  `tx` commands through the daemon, with a small and a large store.
  It is the baseline for the daemon removal.
- [`tx run` views](tx-run/README.md): the shelved work on builds that
  see staged edits. Clone timings and disk use on macOS, the ways to
  get a union file system on macOS, and what other tools do. Gives
  findings and makes no decision.

## Tags

- **R**: read directly in fetched source, paper, or repository.
- **U**: unverified; from a search summary, third-party writeup, or
  memory.
- **I**: inference.
