# Release tx

GitHub Releases is the public distribution channel.
Users install a prebuilt binary with one shell command.
They do not need Cargo, Node.js, a service account, or administrator access.

## What ships

Each release contains:

- Native macOS binaries for Apple Silicon and Intel.
- Static Linux binaries for ARM64 and x86-64.
- A shell installer that selects the correct binary.
- SHA-256 checksums and GitHub build attestations.
- The source archive and release manifest.

Binary archives also include the agent skill and Neovim plugin.
Native Windows is not supported. Use WSL2.

`dist-workspace.toml` pins cargo-dist and defines the package contents.
The release workflow owns job order and publication.
Do not run `dist init` to replace that workflow.
The custom workflow ensures installed-binary tests finish before publication.

Packaging adds a native `shasum` fallback for macOS.
The installer stops if neither `sha256sum` nor `shasum` is available.
The preparation step rejects unknown verifier templates when cargo-dist
changes.

## Test before the first release

Pull requests build all four targets and test their installers.
The workflow also runs the existing format, lint, layer, documentation,
audit, and Rust test checks.
Pull requests never publish releases.

After merging, run the **Release** workflow manually on `main`.
Manual runs build and test everything without publishing.
They do not test attestations, release permissions, or publication.
Download `release-complete` from the successful run to inspect its files.

The install tests cover:

- A fresh installation and current-shell PATH setup.
- Version and help output.
- An edit that leaves disk unchanged until commit.
- A rejected edit, undo, and commit.
- Reinstallation and a custom install path containing spaces.
- Failed downloads and corrupt archives that preserve the installed binary.
- Valid archives with altered executables rejected by checksum verification.
- Missing checksum tools and unexpected installer templates rejected safely.

## Publish a version

1. Set `[workspace.package].version` in `Cargo.toml`.
2. Run `cargo check --workspace` to update workspace versions in `Cargo.lock`.
3. Update affected documentation and commit the release changes.
4. Merge the changes into `main` and wait for CI.
5. Tag that commit with the same version:

   ```sh
   git tag -a v0.1.0 -m "release v0.1.0"
   git push origin v0.1.0
   ```

The release plan rejects tags that do not match the package version.
CI builds all targets, generates the installer, and tests installed binaries.
Only the final publish job receives release write permissions.
It uploads assets to a draft before making the release public.
The publish job uses `GITHUB_TOKEN` and needs no additional publishing secret.

Use a version such as `0.2.0-rc.1` and tag `v0.2.0-rc.1` for a prerelease.
Prereleases do not replace the latest stable installer.

## Recover a failed run

Fix build or test failures before publishing.
For a transient runner or upload failure, rerun failed jobs.
An interrupted upload can resume against its draft release.
The publish job refuses to replace assets in an already-public release.
Publish a new patch version when public binaries need a fix.

## Check packaging locally

Install cargo-dist `0.34.0`, then use the repository recipes:

```sh
cargo install cargo-dist --version 0.34.0 --locked
just release-plan v0.1.0
just release-build aarch64-apple-darwin v0.1.0
just release-package v0.1.0
just release-smoke aarch64-apple-darwin
```

Replace the target with your machine's target.
Linux builds need `musl-tools`.
Local packaging tests only the archives you built.
CI combines all four platform manifests before it generates the public
installer.

`scripts/test_release.py` serves test downloads on localhost.
It installs into temporary directories and does not change your real shell
profile or installed `tx`.

## Public rollout

For the first rollout, use a tagged prerelease to verify publication.
Set the package version to `0.1.0-rc.1` and follow the publish steps with tag
`v0.1.0-rc.1`.
Check the release attestations and its exact-version install command.
This tests publication without changing the latest stable installer.

Then publish version `0.1.0` with tag `v0.1.0`.
Verify the stable install command on a clean machine.
Link users to [Install and try tx](getting-started.md).
The guide shows a complete edit and commit without cloning this repository.
Link agent users to [Coordinate agents](agents.md).

Use the same install command for upgrades.
The initial release uses GitHub only.
The project can add Homebrew and package registries when users need them.
This setup needs no tap repository or registry credentials.
