# tx: a transactional staging area for coding agents and humans

**Stage multi-file edits before they reach your files. Review, rebase,
undo, and commit to disk when ready.**

[![CI][ci-badge]][ci]
[![Docs][docs-badge]][site]
[![License: MIT][license-badge]](LICENSE)

Coding agents usually write straight to disk, one file at a time.
Half-finished edits break your working tree before you can review them.
When two agents edit the same file, shifted line numbers cause silent
overwrites or wasted retries.

`tx` puts a local staging area in front of your files.
An agent stages an entire multi-file change as one atomic program.
Parallel edits rebase automatically when unrelated lines move, and
overlapping edits fail loudly instead of clobbering each other.
Your working files on disk stay untouched until you run `tx commit`.

![Disk stays untouched until tx commit](docs/images/overview.svg)

## What it looks like

Move a function to another file and update its import in one atomic
request, without repeating the function body:

```sh
tx exec --intent "move parse_kv_pairs to parsers.py" <<'TX'
move
  file
    | pipeline.py
  target
    | block indent
  where
    | def parse_kv_pairs(
  to
    | parsers.py
  place
    | after last line

sub
  file
    | pipeline.py
  target
    | all lines
  find
    | ^(from parsers import .*)$
  with
    | $1, parse_kv_pairs
  expect
    | 1
end
TX
```

```text
OK tx#1 line 1: move 4 lines pipeline.py@v2 -> parsers.py@v2 18..21
OK tx#1 line 11: sub 1 substitution in pipeline.py@v2
```

Inspect the staged diff, undo the whole transaction, or write it to disk:

```sh
tx diff              # review staged changes; disk is still untouched
tx undo              # revert both files in one step if needed
tx commit            # write selected files to disk atomically per file
```

## What problems tx solves

- **Unfinished agent edits on disk**: keep changes staged until
  you review them with `tx diff` or follow them live in `tx watch`.
- **Multi-file refactors without partial state**: group edits across
  several files into one `tx exec` program. All statements succeed
  together, or none apply.
- **Parallel agents colliding on one file**: `tx` tracks buffer versions
  (`src/main.rs@v3`) and rebases line numbers past earlier edits above
  your target. Overlapping edits return a conflict instead of overwriting
  work.
- **Noisy tool round trips**: six verbs (`replace`, `delete`, `insert`,
  `move`, `sub`, `create`) let an agent target lines, blocks, or regions
  in one request without an MCP server or language-specific AST parsers.
- **Safe handoff**: `tx diff` prints staged work as a unified patch that
  `git apply` accepts, without touching the working tree.

`tx` checks edit placement and expected match counts, not code
correctness.
Builds and tests read disk files. Commit the required files before you
run them, or use `tx run --agent NAME -- COMMAND` (macOS only for now).
It shows the staged edits of NAME to the command, and the disk does
not change. It stages the tracked files that the command changes. It
exits with the code of the command. The codes 125, 126 and 127 mean
that `tx` failed, the command cannot run, or the command was not found.
See [ADR-0013](docs/adr/0013-tx-run-builds-staged-edits-in-a-view.md).
`tx gc` removes the views that `tx run` made. The next run makes them again.
A `tx commit` writes files atomically one at a time, and does not create
a Git commit.
See [limits and guarantees](docs/limits.md) for the exact boundaries.

## Install

Install on macOS or Linux (or WSL2 on Windows) without Rust or
administrator access:

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
export PATH="$HOME/.local/bin:$PATH"
tx --version
```

Or install from source with Rust `1.100.1`:

```sh
cargo install --locked --git https://github.com/janbjorge/tx tx-cli
```

## Start using tx

Follow [install and try tx](docs/getting-started.md) to run a complete
first edit in two minutes.
Read [edit programs](docs/exec.md) to see all six verbs with visual
examples, and [review, test, and share changes](docs/workflow.md) for the
daily workflow.

To use `tx` with a coding agent, read
[work with coding agents](docs/agents.md) and give your agent the
[bundled skill](.agents/skills/tx/SKILL.md) or [agent index](llms.txt).
Optional [enforcement hooks](.agents/skills/tx/references/hooks.md) can
redirect supported edit tools to `tx`.
In Claude Code, install the skill and hooks as a plugin:

```sh
claude plugin marketplace add janbjorge/tx
claude plugin install tx@tx
```

## Documentation and development

The [documentation site][site] covers live watch, editor previews,
conflict recovery, the full command reference, and the
[agent benchmark](docs/benchmarks.md).
Decision records live in [docs/adr/](docs/adr/README.md).

To build and test locally, read
[the development guide](docs/development.md) and run `just check`.
Build and preview the documentation site with `just docs-build` and
`just docs-serve`.

## License

MIT. See [LICENSE](LICENSE).

[ci-badge]: https://github.com/janbjorge/tx/actions/workflows/ci.yml/badge.svg
[ci]: https://github.com/janbjorge/tx/actions/workflows/ci.yml
[docs-badge]: https://img.shields.io/badge/docs-user%20guide-006c67
[license-badge]: https://img.shields.io/badge/license-MIT-blue.svg
[site]: https://janbjorge.github.io/tx/
