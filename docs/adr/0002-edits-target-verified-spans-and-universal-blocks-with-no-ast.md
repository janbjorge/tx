# ADR-0002: Edits target verified spans and universal blocks with no AST

Status: Accepted 2026-12-09; revised 2026-12-10

## Context

Agents need reliable edits without repeating large amounts of file text.
Verbatim `str_replace` repeats `old_string` on each edit. Small whitespace
mismatches can reject the edit. Bare line ranges reduce output tokens,
but they do not check the target text.

In the [edit interface research][research], bare ranges silently broke
20% of large first edits. Of those broken edits, 62% needed a one-line
boundary correction to parse. Runs with a rejected first targeted edit
cost 1.2x to 1.8x as much as runs with an accepted first edit.

AST editors can improve correctness for supported languages. They need
language grammars for code and formats such as YAML, TOML, Markdown,
SQL, and `.env`. Invalid files during a refactor can limit AST editing.

## Decision

`tx` is file-agnostic and contains no AST parser. Edits use three
primitives that do not require language grammars:

1. A verified line span uses `lines N..N` with boundary anchors (`first|`
   and `last|`). Each whitespace-trimmed boundary line contains its anchor
   text.
2. A structural block uses `indent`, `brace`, `bracket`, `paren`, or `para`.
   A `where|` line locates its first line and verifies the target.
   `tx peek --block <kind>:<line>` reads the same block.
3. A regex substitution (a `sub` statement) replaces matches per line in
   one or more files as one atomic staged transaction. Zero matches, a
   wrong `expect` count, or an unchanged result rejects the transaction.
   The match and the count check the content.

An edit program (ADR-0011) expresses these primitives. It locates one line
or one block by literal text, which needs no language parser. A numbered
span in a program does not snap. A wrong anchor rejects the program.

The JSON ops of `tx batch` keep the anchor fields and a snapping rule.
When an anchor misses its line, `tx` checks the two lines above and below.
It snaps to the match only when exactly one nearby line matches.
The `OK` line reports each snap. Zero or several candidates cause a
conflict. An empty anchor never snaps.

A snap onto lines changed since the caller's version causes a conflict.
Otherwise, snapping can correct a boundary error without rejecting the
edit. `tx find` and `tx peek` return narrow views with monotonic buffer
versions (`path@vN`). Conflicts return exit code 2. Target context in a
span conflict supports a retry without a separate read.

Rejected alternatives:

- Verbatim `str_replace` only: the cited research reports double output
  cost for large edits. It also makes structural deletes and cross-file
  moves difficult to express.
- Bare line ranges: the cited benchmark found silent parse failures in
  20% of large first edits.
- Line-hash prefixes (`hashline`): cited benchmarks found 8% to 38% higher
  total dollar cost from extra input tokens on each read.
- Embedded Tree-sitter ASTs: each language needs grammar maintenance.
  Unsupported formats and invalid files limit their use.
- Raw Vim keystroke chains: cursor arithmetic such as `7j` can fail.
  Without visual feedback after each step, errors can remain unnoticed.
- Strict anchors without snapping: a one-line boundary error rejects the
  edit. The cited research shows higher costs after first-edit rejection.
  Snapping stays in `tx batch` only.
- Whole-line replacement for renames: the agent repeats each changed
  line. A `sub` statement sends only the pattern and the replacement.

## Consequences

- The same edit primitives work on Rust, Python, JSON, YAML, TOML, SQL,
  Markdown, and invalid files during a refactor.
- `tx` needs no C grammar dependencies.
- `tx` does not apply syntax-based formatting to comments or blank lines.
- A `sub` statement provides textual replacement, not type-aware semantic
  rename. Users run their own linters or compilers after commit.

[research]: https://github.com/janbjorge/tx/blob/main/research/EDIT_INTERFACES.md
