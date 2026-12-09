# Development

The crate boundaries keep changes testable.
Read the [architecture guide](architecture.md) before you choose a crate
for new behavior.

## Build from source

Install Rust `1.100.1`, [just][just], and [uv][uv].
Then run:

```sh
git clone https://github.com/janbjorge/tx.git
cd tx
just build
just install
```

`just install` installs the `tx` binary with Cargo.
It replaces the installed version.

## Run the checks

```sh
just check
```

This command runs five checks:

| Command | Check |
| --- | --- |
| `just fmt --check` | Rust formatting. |
| `just lint` | Clippy with warnings denied. |
| `just layers` | Crate dependency boundaries. |
| `just docs` | Skill sync, source links, book navigation, and doc tests. |
| `just test` | Rust workspace tests. |

Use the individual commands while you work.
Keep business logic in the domain and application crates.
Do not weaken the layer check to permit an outward dependency.

CI also runs `just audit` against the RustSec advisory database.
Install its tool with `cargo install cargo-audit --version 0.23.0 --locked`.
Run `just audit` after dependency changes.

Run the first-edit tutorial against the built binary:

```sh
just build
just docs-examples
```

This test executes commands from the published tutorial in a temporary
workspace. CI runs it after the Rust tests.

## Build the documentation

Install the same mdBook version that CI uses:

```sh
cargo install mdbook --version 0.5.4 --locked
```

Build the site and check its local links:

```sh
just docs-build
```

The generated site is in `book/`.
Do not commit that directory.

Preview the documentation:

```sh
just docs-serve
```

Open `http://localhost:3000`.
The preview rebuilds when source files change.

The [writing guide](writing.md) explains page structure and prose rules.

## Publish with GitHub Pages

The Pages workflow builds pull requests and checks the rendered links.
Pushes to `main` also deploy the generated site.
You can run the workflow manually on `main`.

The repository's Pages source must be **GitHub Actions**.
The deployment uses the `github-pages` environment.
It publishes at [janbjorge.github.io/tx][site].
Only the deployment job receives Pages write permissions.

The site describes `main`, not a separate release version.
Update related docs with each behavior change.

## Change a design decision

Read the relevant [decision record](adr/).
Update that record when the decision changes.
Add a new record for a new architectural choice.
Keep the record and implementation in the same commit.

The [repository guidelines][guidelines] define code and commit conventions.

[just]: https://github.com/casey/just
[uv]: https://docs.astral.sh/uv/
[site]: https://janbjorge.github.io/tx/
[guidelines]: https://github.com/janbjorge/tx/blob/main/AGENTS.md
