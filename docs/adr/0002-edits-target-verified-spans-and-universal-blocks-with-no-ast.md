# ADR-0002: Edits target quoted text with no AST

Status: Accepted 2026-12-09; revised 2026-12-23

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

1. Quoted whole lines. The lines must be in exactly one place.
2. A span from `start` lines down to the first `end` lines below them. `tx`
   checks the span for edits by other actors since the last read.
3. A regex substitution (`replace` with `find`) replaces matches per line in
   one or more files as one atomic staged transaction. A file with no match
   or an unchanged result rejects the transaction. The reply gives the
   count.

An edit program (ADR-0011) expresses these primitives. `tx exec` is the
only edit interface.

Structural blocks (`indent`, `brace`, `bracket`, `paren`, and `para`) select
lines in reads only. `tx peek --block <kind>:<line>` reads a block. No
language parser is necessary.

The owner removed `tx batch` and its JSON ops on 2026-12-10. Their anchor
snapping went with them.

`tx find` and `tx peek` return narrow views with monotonic buffer
versions (`path@vN`). Conflicts return exit code 4. Target context in a
span conflict supports a retry without a separate read.

Rejected alternatives:

- Quoted text only, with no span: the cited research reports double output
  cost for large edits with verbatim `str_replace`. A `start` and `end`
  span keeps a long target short, and `move` sends no new text.
- Bare line ranges: the cited benchmark found silent parse failures in
  20% of large first edits.
- Line-hash prefixes (`hashline`): cited benchmarks found 8% to 38% higher
  total dollar cost from extra input tokens on each read.
- Embedded Tree-sitter ASTs: each language needs grammar maintenance.
  Unsupported formats and invalid files limit their use.
- Raw Vim keystroke chains: cursor arithmetic such as `7j` can fail.
  Without visual feedback after each step, errors can remain unnoticed.
- Numbered spans with anchor lines, which edit programs had until
  2026-12-22: the agent needs line numbers from a read.
- Whole-line replacement for renames: the agent repeats each changed
  line. A pattern `replace` sends only the pattern and the replacement.

## Consequences

- The same edit primitives work on Rust, Python, JSON, YAML, TOML, SQL,
  Markdown, and invalid files during a refactor.
- `tx` needs no C grammar dependencies.
- `tx` does not apply syntax-based formatting to comments or blank lines.
- A pattern `replace` changes text. It does not do a type-aware semantic
  rename. Users run their own linters or compilers after commit.

[research]: https://github.com/janbjorge/tx/blob/main/research/EDIT_INTERFACES.md
