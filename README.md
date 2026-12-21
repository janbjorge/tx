# tx: a transactional staging area for coding agents and humans

**Your coding agent stops editing your files until you say so.**

[![CI][ci-badge]][ci]
[![Docs][docs-badge]][site]
[![License: MIT][license-badge]](LICENSE)

Coding agents write straight to your disk. By the time you look,
several files have changed, and some are half done. To back out, you
must pick through Git.

`tx` puts a staging area between the agent and your files. The agent's
edits stay in memory. You review them, test them, and then decide what
reaches disk.

![Disk stays untouched until tx commit](docs/images/overview.svg)

## The loop

The agent stages a change. Nothing on disk changes yet. You review it
like any other patch:

```sh
tx diff                  # a patch that git apply accepts
tx watch                 # or follow the agent live
tx run -- cargo test     # test the staged edits, disk stays as it is
```

If you like it, write it. If not, drop it:

```sh
tx commit                # write the staged files to disk
tx undo                  # or undo the latest transaction
```

After the commit, your compiler, tests, and Git see normal files.

## Why not just use Git?

Git records a change after it is on your disk. With an agent, the
damage is already there: a broken build, and a tree that no other tool
can trust. `tx` holds the edits back until you accept them.

`tx` also helps when several agents work in one directory. Each file
has a version, such as `src/main.rs@v3`. When another agent adds lines
above your target, `tx` shifts your line numbers. It refuses edits that
overlap, so no agent overwrites another.

Each `tx exec` is one transaction: all its edits stage, or none do. An
edit names the text it expects. If that text is not there, `tx` refuses
the edit instead of writing in the wrong place.

The agent writes the edit programs, so you rarely type one. To see the
notation, read [edit programs](docs/exec.md).

## What tx is not

`tx` is not an IDE and does not replace Git. A `tx commit` writes files
to disk and does not create a Git commit. `tx` checks where an edit
lands, not whether the code is correct. See
[limits and guarantees](docs/limits.md) for the exact boundaries.

## Install

Install the binary, then add the `tx` skill to your coding agents with
the [`skills`](https://github.com/vercel-labs/skills) CLI:

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
npx skills add janbjorge/tx -g
```

This works on macOS and Linux (or WSL2 on Windows) without Rust or
administrator access.
Read [install by hand](docs/getting-started.md#install-by-hand) for a
source build, a manual skill install, or the Claude Code plugin with
hooks.

## Start using tx

Follow [install and try tx](docs/getting-started.md) to run a complete
first edit in two minutes.
Read [edit programs](docs/exec.md) to see all six verbs with visual
examples.
Read [review, test, and share changes](docs/workflow.md) for the daily
workflow.

To use `tx` with a coding agent, read
[work with coding agents](docs/agents.md). Agents can also read the
[agent index](llms.txt).

## Documentation and development

The [documentation site][site] covers live watch,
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
