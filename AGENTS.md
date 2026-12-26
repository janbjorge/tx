# AGENTS.md

`tx` is a file-agnostic transactional file editor for coding agents and
humans, written in Rust. The records in `docs/adr/` hold settled
decisions. If a record and this file disagree, the record is correct.

## Hard constraints

1. Follow the hexagonal crate architecture (ADR-0006). Business logic
   depends inward on `tx-domain` and ports, never on infrastructure. Do
   not weaken `scripts/check_layers.py` to make a change pass.
2. Keep `tx` file-agnostic with zero AST parsers (ADR-0002) and never
   mutate disk before `tx commit` (ADR-0005).

## Coding philosophy

Simple code that fits the existing model wins over clever code.

- Follow the existing model. Find how this code already solves the same
  kind of problem, then solve yours the same way.
- Put each rule in the layer that owns it (ADR-0006). An adapter holds no
  business rule, and the CLI only connects the parts.
- Choose the simplest correct solution. Fix the root cause, and remove
  code before you add code. Complexity needs a concrete reason.
- Do not add an option, a wrapper, or an abstraction for a later need.
- Test where a defect costs something: a changed behaviour, a refusal, lost
  text, or a wrong result. The test must fail without your change.
- Do not test trivial code, and do not test one fact two times.
- Add concurrency or property tests for conflict checks and undo.

## Architecture

Under `crates/`:

- `tx-domain`: pure, synchronous, zero-I/O domain (`Buffer`,
  `BlockKind`, `LineDelta` conflict checks, checksum verification,
  protocol types). Must not depend on `std::fs`, `std::net`, or `tokio`.
- `tx-lang`: pure, synchronous parser, canonical printer, and reference
  text for the `tx exec` notation. It has no I/O and no dependencies.
  Only `tx-app` uses it. `tx-app` exports the reference text to the CLI.
- `tx-app`: synchronous workspace use cases (`Workspace`, atomic
  `exec`, `undo`, `commit`) and the `FileStore` and `Store` port
  traits. It depends on `tx-domain` and `tx-lang`.
- `tx-store-sqlite`: SQLite adapter for the `Store` port, with the
  schema. It depends on `tx-app` and `tx-domain`.
- `tx-local`: the in-process path that each `tx` command runs: workspace
  root resolution, `tx init`, and requests against `.tx/state.db`.
- `tx-sandbox`: the macOS and Linux backends of the `Sandbox` port for
  `tx run` (ADR-0014), and the process supervisor that they share.
- `tx-tui`: `ratatui` live human TUI (`tx watch`).
- `tx-cli`: thin `tx` binary composition root.

`scripts/check_layers.py` enforces crate boundaries in CI.

## Working standards

Write prose in ASD-STE100 Simplified Technical English (ADR-0008): one
topic per sentence, active voice, simple tenses, max 20 words for
instructions and 25 for descriptions. Wrap markdown at 78 columns. Do
not use em dashes.

- Edit existing files with `tx` (`tx peek`, `tx exec`, `tx commit`).
  Create new files directly or with a `tx exec` `create` call.
- Read affected code and tests first. Keep changes within scope, without
  unrelated cleanup.
- Keep functions under 70 lines, forbid `unsafe`, use whole-word
  identifiers (`min_ident_chars`), and prefer plain `for` loops and
  `let ... else` early returns over closure chains (ADR-0007).
- Silence a lint only with `#[expect(..., reason = "...")]`.
- Comments explain the non-obvious *why* or invariants. Omit narration,
  ticket references, and `# TODO` comments. Put design rationale in
  `docs/adr/`.
- Before adding a crate dependency, inspect `std`. Add a crate only for
  a capability `std` lacks or a measured gain.
- Non-TTY CLI output must stay compact, deterministic, and free of ANSI
  escape codes (ADR-0004).
- Always run `git --no-pager` for git commands that produce output.

## Documents

A change is complete only when every document that describes it is
correct again. Fix documents in the same commit as the code.

- `docs/`: mdBook source for GitHub Pages (ADR-0010). Start with why,
  then explain how. Follow `docs/writing.md`. List only public guide
  pages in `docs/SUMMARY.md`. Keep contributor guidance and ADRs in
  the repository, outside the book navigation.
- `docs/adr/`: if a change alters a settled decision, edit that record
  and update its revised date (ADR-0001). Record new architectural
  forks in a new numbered ADR and list it in `docs/adr/README.md`.
- `research/`: state empirical findings with evidence tags (`R`, `U`,
  `I`). Make no decisions in `research/`.
- `README.md` and this file: keep commands, flags, exit codes, and
  layer maps accurate.

## Verification

Run checks through `just` locally and in CI. Never weaken lints to
silence a warning without an explicit reason.

```bash
just fmt --check   # rustfmt across workspace
just lint          # cargo clippy --workspace --all-targets -- -D warnings
just layers        # hexagonal crate boundary check
just docs          # skill sync, doc sources, and checker tests
just test          # cargo test --workspace
just py-test       # Python unit tests for the benchmark and layer check
just check         # runs all six gates above
just run-e2e       # tx run on a Mac: real mounts and real builds
just run-e2e-linux # tx run on Linux, in a container (needs Docker)
just fuzz-deep     # property tests, 1000000 cases, release (CI runs 100000)
```

Run both `run-e2e` recipes when you change `tx run`. Prove a claim about a
real tool with a test in `crates/tx-cli/tests/run.rs`, which runs on both
systems. `testcontainers` starts the Linux container on each host with Docker.

For site changes, also run `just docs-build` with mdBook `0.5.4`.
Use `just docs-serve` to preview the site at `http://localhost:3000`.

## Commit conventions

Use short, lowercase imperative Conventional Commits (`feat:`, `fix:`,
`refactor:`, `docs:`, `test:`, `ci:`). Explain why in the body when not
obvious. Make one logical change per commit and update affected docs
in the same commit.

Commit directly to `main`. Do not create branches or worktrees unless
the person asks for them.
