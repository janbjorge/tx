# tx

[![CI][ci-badge]][ci]
[![License: MIT][license-badge]](LICENSE)

A place to review file edits before they change your working files.

An agent can change several files before you see its first result.
With several agents, it can also become difficult to separate their work.
`tx` keeps edits in a shared staging area until you choose to write them.
You can inspect the changes, undo the latest staged transaction, or send
the diff to someone else as a patch.

`tx` is a transactional text file editor, written in Rust.
People and agents use the same local CLI.
It works with source code, configuration, and documentation without
language-specific parsers.

## Keep your existing workflow

Ask an agent to prepare a change through `tx`.
Use `tx diff` to review the result, or keep `tx watch` open while it works.
When the required files are ready, run `tx commit` to write them to disk.
Then use your normal build, tests, and Git commands.

With multiple agents, `tx` adjusts line numbers across unrelated edits.
It rejects overlapping versioned edits so one agent cannot silently
replace another agent's change through that edit.
Names and intent messages help you understand who changed what and why.

`tx` checks edit placement, not code correctness.
Builds and tests read disk files, so commit the required files before testing.
A `tx commit` does not create a Git commit.
See [limits and guarantees](docs/limits.md) for the exact boundaries.

## Install

Install on macOS or Linux without Rust or administrator access.

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
export PATH="$HOME/.local/bin:$PATH"
tx --version
```

The installer selects Apple Silicon, Intel, ARM64, or x86-64 automatically.
Windows users can run it inside WSL2.
If no release is available yet, install from source with Rust `1.100.1`.

```sh
cargo install --locked --git https://github.com/janbjorge/tx tx-cli
```

## Try it with your work

Start with [one small edit](docs/getting-started.md).
The example shows the difference between staged text and the file on disk.
Then read [review, test, and share changes](docs/workflow.md) for the daily
workflow.

For agent work, read [work with coding agents](docs/agents.md).
Give your agent the [bundled skill](.agents/skills/tx/SKILL.md) or
[agent index](llms.txt).
Agents use the CLI directly and do not need an MCP server.
An agent edits with `tx exec` and an [edit program](docs/exec.md).
One program can hold several edits that must succeed together.
Optional [enforcement hooks](.agents/skills/tx/references/hooks.md) can
redirect supported edit tools to `tx`.

The [documentation site][site] includes editor tools, conflict recovery,
and the command reference.
Run `tx <command> --help` for flags in your installed version.

## Understand and contribute

The [architecture guide](docs/architecture.md) explains how `tx` works.
The [development guide](docs/development.md) covers local builds and checks.
For a local checkout, run `just install` to install the binary.
Run all local checks with `just check`.
Run `just docs-build` to build and check the documentation site.
Use `just docs-serve` to preview it locally.

The [writing guide](docs/writing.md) covers human-first ASD-STE100 prose.
The [release guide](docs/releasing.md) explains distribution.
The [decision records](docs/adr/README.md) preserve design choices.

## License

MIT. See [LICENSE](LICENSE).

[ci-badge]: https://github.com/janbjorge/tx/actions/workflows/ci.yml/badge.svg
[ci]: https://github.com/janbjorge/tx/actions/workflows/ci.yml
[license-badge]: https://img.shields.io/badge/license-MIT-blue.svg
[site]: https://janbjorge.github.io/tx/
