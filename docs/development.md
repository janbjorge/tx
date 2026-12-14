# Development

A local build lets you test a change before other people use it.
This guide covers the build, verification, and documentation work for a
contribution.
It stays in the repository, outside the public book.

## Set up a local build

Install Rust `1.100.1`, [just][just], and [uv][uv].
Clone the repository, then build and install the binary:

```sh
git clone https://github.com/janbjorge/tx.git
cd tx
just build
just install
```

`just build` builds the workspace binaries.
`just install` uses Cargo to install `tx` and replace the installed version.

## Choose where the change belongs

The crate boundaries keep business logic separate from infrastructure.
Read the [architecture guide](architecture.md) before you choose a crate
for new behavior.
Keep business logic in the domain and application crates.
Do not weaken the layer check to permit an outward dependency.

Read the relevant [decision record][decisions] before you change a design.
Update that record when the decision changes.
Add a new record for a new architectural choice.
Keep the record and implementation in the same Git commit.

The [repository guidelines][guidelines] define code and Git commit
conventions.

## Verify the change

Run the complete local checks before you submit the change:

```sh
just check
```

This command runs the five checks below.
Use individual commands while you work to get feedback on a specific part.

| Command | Check |
| --- | --- |
| `just fmt --check` | Rust formatting. |
| `just lint` | Clippy with warnings denied. |
| `just layers` | Crate dependency boundaries. |
| `just docs` | Skill sync, source links, book navigation, and doc tests. |
| `just test` | Rust workspace tests. |

CI also runs `just audit` against the RustSec advisory database.
It also runs `just dead-code`, which fails on unused items, `pub` items
that no other crate can reach, and crate dependencies that no source file
names.
Install cargo-audit `0.23.0` and cargo-machete `0.10.1` to run both
checks locally:

```sh
cargo install cargo-audit --version 0.23.0 --locked
cargo install cargo-machete --version 0.10.1 --locked
just audit
just dead-code
```

Run the first-edit tutorial against your built binary:

```sh
just build
just docs-examples
```

The test executes the published tutorial commands in a temporary workspace.
CI runs this test after the Rust tests.

## Measure agent success

The benchmark runs a coding agent on real commits and scores the files it
leaves behind.
Run it after you change the edit notation, the parser, or the help text.
The [benchmark guide](benchmarks.md) explains the corpus, the runner, and
the free replay of a saved run.

## Update and preview the documentation

Update related documentation whenever behavior changes.
The [writing guide][writing] explains page structure and prose rules.
The public site describes `main`, not a separate release version.

Install mdBook `0.5.4` to match CI:

```sh
cargo install mdbook --version 0.5.4 --locked
```

Run the site build after `just check` when you change the site:

```sh
just docs-build
```

This command builds the site in `book/` and checks its local links.
Do not include that directory in a Git commit.

Start the live preview to inspect your changes:

```sh
just docs-serve
```

Open `http://localhost:3000`.
The preview rebuilds when source files change.

## Publish the site

The Pages workflow builds pull requests with documentation changes and
checks the rendered links.
Matching pushes to `main` also deploy the generated site.
Run the workflow manually on `main` when you need another build and
deployment.

Set the repository's Pages source to **GitHub Actions**.
The deployment uses the `github-pages` environment.
It publishes at [janbjorge.github.io/tx][site].
Only the deployment job receives Pages write permissions.

[just]: https://github.com/casey/just
[uv]: https://docs.astral.sh/uv/
[site]: https://janbjorge.github.io/tx/
[guidelines]: https://github.com/janbjorge/tx/blob/main/AGENTS.md
[decisions]: https://github.com/janbjorge/tx/tree/main/docs/adr
[writing]: https://github.com/janbjorge/tx/blob/main/docs/writing.md
