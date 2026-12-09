# ADR-0007: Code reads plainly, and clippy holds it there

Status: Accepted 2026-12-09

## Context

Agents write much of `tx`, and people read it. Without automated lints,
agent-written Rust drifts toward one-letter variable names, long
functions, nested closure chains, and unnecessary `unsafe` blocks.
Written rules alone do not hold across sessions.

## Decision

Every workspace crate opts into `[workspace.lints]` with `clippy`
enforced via `-D warnings` in CI (`just lint`):

- `unsafe_code = "forbid"` across the entire workspace. `tx` uses pure
  Rust with zero C FFI, so no `unsafe` block is permitted anywhere.
- `clippy::pedantic` and `clippy::min_ident_chars` enforce whole-word
  identifiers and idiomatic Rust.
- `clippy.toml` caps functions at 70 lines (`too-many-lines-threshold`).
- Plain `for` loops and `let ... else` early returns are preferred over
  long iterator or `Option` closure chains, so the `manual_*` loop
  lints stay off.
- Comments explain why or invariants, not what; `missing_errors_doc`,
  `missing_panics_doc`, and `must_use_candidate` stay off.
- Silencing any lint requires `#[expect(..., reason = "...")]`.

Rejected alternatives:

- Style guide in `AGENTS.md` without clippy enforcement: rules drift as
  soon as an agent forgets them.
- Permitting `unsafe` for micro-optimizations: `tx` is bound by IPC and
  LLM latency, not raw pointer throughput.

## Consequences

- Agents that introduce `unsafe`, one-letter names, or 70+ line
  functions fail `just lint` immediately.
- Code is slightly more verbose because whole words and plain loops
  take more lines than one-letter closures.
