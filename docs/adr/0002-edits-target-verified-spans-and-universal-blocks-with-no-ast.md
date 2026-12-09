# ADR-0002: Edits target verified spans and universal blocks with no AST

Status: Accepted 2026-12-09; revised 2026-12-09

## Context

Coding agents lose tokens and reliability at the edit interface.
Verbatim `str_replace` quotes `old_string` on every edit, which wastes
output tokens and fails on small whitespace mismatches. Bare line
ranges save output tokens, but break files silently in 20% of large
edits. Of those broken edits, 62% are one boundary line off. A run
whose first edit is rejected costs 1.2x to 1.8x as much
(`research/EDIT_INTERFACES.md`).
AST-based editors avoid syntax errors on supported languages, but fail
on non-code files (YAML, TOML, Markdown, SQL, `.env`), fail on broken
files mid-refactor, and require bundling and maintaining dozens of
language grammars.

## Decision

`tx` is file-agnostic and contains no AST parser. Every edit uses one
of three zero-grammar primitives:

1. A verified line span: `start..end` paired with short boundary
   anchors (`--start` and `--end`). An anchor is text that the
   whitespace-trimmed line contains.
2. A universal structural block: `indent:<line>`, `brace:<line>`,
   `bracket:<line>`, `paren:<line>`, or `para:<line>`, paired with a
   line anchor (`--match`).
3. A regex substitution (`tx sub`): a per-line `regex` replacement in
   one or more files as one atomic transaction. Zero matches, a wrong
   `--expect` count, or an unchanged result rejects the transaction.
   The match and the count are the content check.

An anchor that does not match at its line snaps to the only matching
line within 2 lines above or below. The `OK` line reports each snap.
Zero or several nearby candidates give a conflict. An empty anchor
never snaps. A snap onto lines changed since the caller's version
gives a conflict. Snapping repairs the common off-by-one boundary
without a rejected edit.

Every read returns monotonic buffer versions (`path@vN`) and narrow
viewports (`tx find`, `tx peek`). Every conflict returns exit code 2
and the fresh viewport around the target so the agent recovers in one
turn without a separate read call.

Rejected alternatives:

- Verbatim `str_replace` only: doubles output tokens on large edits and
  cannot express structural deletes or cross-file moves cleanly.
- Bare line ranges: 20% silent parse failure rate on large edits.
- Line-hash prefixes (`hashline`): adds 8% to 38% total dollar cost
  from input-token bloat on every read (`research/EDIT_INTERFACES.md`).
- Embedded Tree-sitter ASTs: breaks on non-code and invalid files, and
  adds per-language grammar maintenance.
- Raw Vim keystroke chains: models fail cursor arithmetic (`7j`) and
  silently corrupt files without per-step visual feedback.
- Strict anchors with no snap: a boundary one line off rejects the
  edit, and each rejected first edit raises run cost.
- Whole-line replacement for renames: the agent emits each changed
  line again. `tx sub` sends only the pattern and the replacement.

## Consequences

- `tx` works identically on Rust, Python, JSON, YAML, TOML, SQL,
  Markdown, and broken files mid-refactor.
- Binary stays small with zero C grammar dependencies.
- Formatting, comments, and blank lines stay exact.
- `tx sub` is a textual rename. `tx` does not provide type-aware
  semantic rename; users run their own linters or compilers after
  commit.
