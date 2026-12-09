# tx

[![CI][ci-badge]][ci]
[![License: MIT][license-badge]](LICENSE)

A transactional file editor for coding agents and humans, written in Rust.

Coding agents usually write directly to disk. Parallel edits can overwrite
each other. Incomplete changes can break a build before you review them.

`tx` stages edits in a local daemon. Source files stay unchanged until you
commit. You can watch agent activity, undo staged changes, and export
patches for review.

[Read the documentation](https://janbjorge.github.io/tx/) or
[start with one edit](docs/getting-started.md).

## Why use tx

- Stage related edits before you change source files on disk.
- Rebase non-overlapping edits when agents share a file.
- Reject overlapping changes instead of silently replacing them.
- Use verified line spans and text blocks without language-specific parsers.
- Review transactions in `tx watch` and undo mistakes before commit.
- Export unified diffs or numbered Git patches for another workspace.

`tx` checks edit placement, not code correctness.
Builds and tests read disk files, so commit the required files first.
A `tx commit` does not create a Git commit.
See [limits and guarantees](docs/limits.md).

## Install

Install on macOS or Linux without Rust or administrator access:

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
export PATH="$HOME/.local/bin:$PATH"
tx --version
```

The installer selects Apple Silicon, Intel, ARM64, or x86-64 automatically.
Windows users can run it inside WSL2.
See [installation and upgrades](docs/getting-started.md) for details.

If no release is available yet, install from source with Rust `1.100.1`:

```sh
cargo install --locked --git https://github.com/janbjorge/tx tx-cli
```

For a local checkout, run `just install`.
See [development](docs/development.md) for tools and build instructions.
See [releasing](docs/releasing.md) for the public rollout process.

## Learn the workflow

1. [Install and try tx](docs/getting-started.md).
2. [Review, undo, commit, and export](docs/workflow.md).
3. [Coordinate coding agents](docs/agents.md).
4. [Recover from conflicts](docs/recovery.md).

The [watch and editor guide](docs/watch.md) covers live review, editor
previews, quickfix output, and the Neovim plugin.
The [command reference](docs/commands.md) groups commands by task.
Run `tx <command> --help` for exact flags in your installed version.

## Use tx with agents

Point agents to [llms.txt](llms.txt) or the
[bundled skill](.agents/skills/tx/SKILL.md).
Agents use the CLI directly. Agents do not need an MCP server.

Optional [enforcement hooks](.agents/skills/tx/references/hooks.md)
redirect existing-file edits to `tx` when `TX_ENFORCE=1`.

## Understand and contribute

The [architecture guide](docs/architecture.md) explains the five Rust
crates and their inward dependencies.
The [decision records](docs/adr/README.md) explain design choices.

Run all local checks with `just check`.
Run `just docs-build` to build and check the documentation site.
Use `just docs-serve` to preview it locally.
See [the writing guide](docs/writing.md) for ASD-STE100 rules.

## License

MIT. See [LICENSE](LICENSE).

[ci-badge]: https://github.com/janbjorge/tx/actions/workflows/ci.yml/badge.svg
[ci]: https://github.com/janbjorge/tx/actions/workflows/ci.yml
[license-badge]: https://img.shields.io/badge/license-MIT-blue.svg
