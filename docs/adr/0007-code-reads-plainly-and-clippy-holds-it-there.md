# ADR-0007: Code reads plainly, and clippy holds it there

Status: Accepted 2026-12-09; revised 2026-12-09

## Context

People need to read and maintain the Rust that agents write.
Automated lints help prevent short names, long functions, nested closure
chains, and unnecessary `unsafe` blocks. Written rules alone do not
provide consistent checks across sessions.

## Decision

Every workspace crate opts into `[workspace.lints]`. CI runs `clippy`
with `-D warnings` through `just lint`.

- Set `unsafe_code = "forbid"` across the workspace. Workspace code uses
  safe Rust without direct C FFI. This rule forbids `unsafe` blocks in
  workspace code; it does not describe dependency internals.
- Use whole-word identifiers. `clippy::pedantic` and
  `clippy::min_ident_chars` check Rust style and short names.
- Keep functions under 70 lines. `clippy.toml` sets
  `too-many-lines-threshold` to 70.
- Prefer plain `for` loops and `let ... else` early returns over long
  iterator or `Option` closure chains. The selected `manual_*` loop
  lints stay off to permit this style.
- Use comments to explain reasons or invariants, not obvious operations.
  `missing_errors_doc`, `missing_panics_doc`, and `must_use_candidate`
  stay off.
- Use `#[expect(..., reason = "...")]` to silence a lint.

Rejected alternatives:

- A style guide in `AGENTS.md` without clippy checks depends on each
  agent remembering every rule.
- Permitting `unsafe` for micro-optimizations weakens the safety boundary.
  The expected benefit is small beside IPC and LLM latency.

## Consequences

- Unsafe workspace code and lint violations fail `just lint`.
- Review still checks whether names use whole words and code reads
  clearly. Lints cannot enforce all parts of that judgment.
- Whole words and plain loops can need more lines than short closures.
