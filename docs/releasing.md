# Release tx

A release gives users tested binaries without a Rust build environment.
Use this guide to check the packages, publish a version, and verify
installation.
GitHub Releases distributes the binaries through a one-command installer.
Users do not need Cargo, Node.js, a service account, or administrator access.

## Understand what ships

Each release contains native macOS binaries for Apple Silicon and Intel.
It also contains static Linux binaries for ARM64 and x86-64.
The shell installer selects the correct binary for the user's machine.
The release includes SHA-256 checksums, GitHub build attestations, the
source archive, and the release manifest.
Binary archives also include the agent skill and Neovim plugin.

The project does not support native Windows.
Use WSL2 on Windows.
The initial release uses GitHub only and needs no tap repository or registry
credentials.
The project can add Homebrew and package registries when users need them.

`dist-workspace.toml` pins cargo-dist and defines the package contents.
The custom release workflow controls job order and publication.
It completes installed-binary tests before publication.
Do not run `dist init` to replace that workflow.

Packaging adds a native `shasum` fallback for macOS.
The installer stops if neither `sha256sum` nor `shasum` is available.
The preparation step rejects unknown verifier templates when cargo-dist
changes.

## Set the package version

Choose the package version before you prepare a release.
Use a version such as `0.2.0-rc.1` and tag `v0.2.0-rc.1` for a prerelease.
Prereleases do not replace the latest stable installer.
Use `0.1.0-rc.1` with tag `v0.1.0-rc.1` for the first rollout.
This tagged prerelease tests publication before the first stable release.

Set `[workspace.package].version` in `Cargo.toml`.
Run the workspace check to update workspace versions in `Cargo.lock`:

```sh
cargo check --workspace
```

## Check packaging locally

Install cargo-dist `0.34.0` to match the release workflow.
Linux builds also need `musl-tools`.
The example below uses version `0.1.0` and the Apple Silicon target.
Replace the version with your package version and the target with your
machine's target.

```sh
cargo install cargo-dist --version 0.34.0 --locked
just release-plan v0.1.0
just release-build aarch64-apple-darwin v0.1.0
just release-package v0.1.0
just release-smoke aarch64-apple-darwin
```

The recipes check the release plan, build the archive, generate the
installer, and test installation.
Local packaging tests only the archives you built.
CI combines all four platform manifests before it generates the public
installer.

`scripts/test_release.py` serves test downloads on localhost.
It installs into temporary directories.
It does not change your real shell profile or installed `tx`.

## Test the release workflow

Update affected documentation and make a Git commit with the release
changes.
Pull requests to `main` build all four targets and test their installers.
The workflow also runs format, lint, layer, documentation, audit, and Rust
test checks.
Pull requests never publish releases.

The installation tests start with a fresh installation and current-shell
PATH setup.
They check version and help output.
They also check that an edit leaves disk unchanged until commit.
A rejected edit, undo, and commit complete the editing checks.

The tests repeat installation and use a custom install path containing
spaces.
Failed downloads and corrupt archives must leave the installed binary
unchanged.
Valid archives with altered executables must fail checksum verification.
The tests also check that missing checksum tools and unexpected installer
templates cause a safe rejection.

Merge the changes into `main` and wait for CI to pass.
Run the **Release** workflow manually on `main` before the first release.
Manual runs build and test everything without publishing.
They do not test attestations, release permissions, or publication.
Download `release-complete` from the successful run to inspect its files.

## Publish the matching tag

Tag the tested Git commit on `main` with the package version.
The example uses `0.1.0`.
Substitute your selected version in both commands:

```sh
git tag -a v0.1.0 -m "release v0.1.0"
git push origin v0.1.0
```

The release plan rejects tags that do not match the package version.
CI builds all targets, generates the installer, and tests installed
binaries.
Only the final publish job receives release write permissions.
It uploads assets to a draft before making the release public.
The publish job uses `GITHUB_TOKEN` and needs no additional publishing
secret.

## Verify public installation

Check the release attestations and its exact-version install command.
For the first rollout, the tagged prerelease tests publication without
changing the latest stable installer.
Publish version `0.1.0` with tag `v0.1.0` after that prerelease passes these
checks.
Verify the stable install command on a clean machine.
Use the same install command for upgrades.

Link users to [Install and try tx](getting-started.md).
The guide shows a complete edit and commit without cloning this repository.
Link agent users to [Work with coding agents](agents.md).

## Recover a failed run

Fix build or test failures before publishing.
Rerun failed jobs after a transient runner or upload failure.
An interrupted upload can resume against its draft release.
The publish job refuses to replace assets in an already-public release.
Publish a new patch version when public binaries need a fix.
