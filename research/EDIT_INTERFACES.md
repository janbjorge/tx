# Edit interfaces for coding agents

Empirical findings on how the file-edit interface affects LLM pass
rate, token cost, and silent file corruption. This file states findings
only; settled decisions live in `docs/adr/`.

## 1. Agent-Computer Interface (SWE-agent, 2024)

- **[U]** Yang et al. (Princeton, 2024) replaced a plain Linux shell
  (`cat`/`sed`) with a windowed file viewer and line-range editor with
  an inline syntax linter. Holding GPT-4 Turbo fixed, SWE-bench Lite
  resolve rate rose from 11.0% to 18.0% (+64% relative).

## 2. Fit, Not Format (Wan et al., Oct 2026)

Source: [Physics of Coding Agents, Part 1](https://wanlanglin.github.io/fit-not-format-edit-harness/)
(CMU, Princeton, McGill, Mila, Columbia; 4,700+ runs across 6 models).

- **[R]** Pass rate hides interface misfit. On large-file refactors,
  GPT-5.6-luna's first edit was accepted in 99% of runs with line
  ranges versus 58% with search/replace, yet both solved 94.4% of tasks.
  The agent loop absorbs rejected edits via retries and bills for each
  lap.
- **[R]** A run whose first targeted edit is rejected costs 1.2x to
  1.8x as much as a run whose first edit succeeds.
- **[R]** Quoting (`str_replace`, `patch`) doubles output cost on large
  edits and raises no-match odds by ~25% when quoted span length
  doubles, but fails visibly (12 rejected, 2 silently broken per 100
  large first edits for `str_replace`).
- **[R]** Bare line ranges save output tokens (1.64x tasks per output
  token on GPT-5.6-luna) but fail silently: 1 rejected, 20 broken per
  100 large first edits. Of broken line-range edits, 62% would parse if
  one boundary moved by a single line.
- **[R]** Verified selection (line range plus short boundary anchors as
  a checksum) cut broken first edits by 63% (luna) to 92% (MiMo) versus
  bare line ranges, and solved 1.43x to 1.77x more tasks per output
  token than search/replace.

## 3. Training exposure and `hashline` (2026)

Sources: [aaroncql](https://aaroncql.com/writings/harness-problem)
(Jun 2026), [Stencil](https://stencil.so/blog/the-harness-problem)
(Feb 2026), [edit-bench](https://nwyin.com/hashline-vs-replace-edit-bench/)
(Mar 2026).

- **[R]** `str_replace` is the most model-agnostic baseline (~100% pass
  rate across frontier and local models) because it uses plain text and
  JSON keys rather than a custom grammar.
- **[R]** OpenAI's V4A `apply_patch` grammar achieves 100% first-call
  success on models post-trained on it (GPT 5.5, Opus 4.8) and 0%
  first-call success on untrained models (Gemini 3.5 Flash, DeepSeek V4
  Flash, Qwen 3.6 35B), causing 6x to 22x input-token retry spirals.
- **[R]** `hashline` (prefixing every read line with a short hash) gave
  large pass-rate jumps on weak models in Stencil's JavaScript/React
  benchmark (Grok Code Fast 1: 6.7% to 68.3%). However, independent
  cost benchmarks showed `hashline` cost 8% to 38% more in total
  dollars than `str_replace` across all 5 tested models because hash
  prefixes inflate input tokens on every read.

## 4. AST-targeted edits (2026)

Sources: [Geometric](https://www.geometric.so/research/ast-edits)
(Apr 2026), Cheng et al. `arXiv:2604.27296` (Apr 2026).

- **[R]** Geometric tested 7 edit formats across Haiku 4.5, o4-mini,
  GPT-5.4, and Opus 4.6. AST edit had 0 format failures (versus 31 for
  unified diff and 11 for `str_replace`) and reached 100% correctness
  on 3 of 4 models.
- **[U]** Cheng et al. (BlockDiff / FuncDiff using tree-sitter) cut
  latency and cost by >30% on edits >300 tokens versus full rewrite,
  while full rewrite remained cheapest on ~50% to 60% of short
  function-level edits where anchor overhead exceeds body length.

## 5. Keyhole Vim editing (`djinnvim`, 2026)

Source: [anschnapp/djinnvim](https://github.com/anschnapp/djinnvim).

- **[R]** Replacing whole-file reads with pattern navigation,
  count-free Vim text objects (`ciw`, `dap`), and mandatory viewport
  echoes kept API cost flat across 500, 2,000, and 10,000-line Python
  files (~$0.33 Sonnet, ~$0.11 Haiku per trial).
- **[R]** Stock Claude Code without Bash grew from $0.21 (500 lines) to
  $1.21 (10,000 lines), and hit $4.60 (~14x keyhole) on 10,000-line
  multi-block deletion tasks.
- **[R]** With Bash enabled, Haiku produced 5 silent corruptions out of
  62 trials (missing regex word boundaries, mangled lookalikes, wrong
  blank-line counts) while claiming success. Keyhole had 3 silent
  errors on Haiku and 0 on Sonnet.
- **[R]** At 500 lines, stock baseline ($0.21 Sonnet) was cheaper than
  keyhole ($0.34 Sonnet). Keyhole wins on large files and locked-down
  no-Bash environments.

## 6. Where token spend actually goes

Source: [token-consumption-benchmark](https://github.com/vagkaratzas/token-consumption-benchmark/blob/main/REPORT.md)
(Jul 2026).

- **[R]** Across an 8-task comprehension suite, input tokens accounted
  for ~88% of total tokens (7,560 input vs 1,004 output). Tools that
  shrink code reads cut total tokens by 54% to 66%, while prose-only
  output compression cut total tokens by <1%.
- **[I]** Any edit tool that only trims output tokens while still
  requiring full-file reads cannot move total session cost by more than
  ~10% to 15%.
