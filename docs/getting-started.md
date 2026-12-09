# Install and try tx

This example shows the main benefit: an edit does not change the source
file until you commit it.

## Install

Prebuilt binaries support macOS and Linux on ARM64 and x86-64.
Windows users need WSL2. Native Windows is not supported.
You do not need Rust or administrator access.

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
export PATH="$HOME/.local/bin:$PATH"
tx --version
```

The installer puts `tx` in `~/.local/bin` and updates your shell profile.
The second command updates the current shell.
For fish, use `fish_add_path "$HOME/.local/bin"` instead.
If your shell cannot find `tx`, open a new terminal.
You can also run `~/.local/bin/tx --version` to check the installed binary.

You can also download an archive from [GitHub Releases][releases].
Archives include the agent skill and Neovim plugin.
SHA-256 checksum files are separate release assets.
The shell installer installs only the binary and shell setup files.

If no release is available yet, install from source with Rust `1.100.1`:

```sh
cargo install --locked --git https://github.com/janbjorge/tx tx-cli
```

For a source checkout, use the [development guide](development.md).

### Upgrade or pin a version

Running daemons continue to use the old executable after an upgrade.
Finish staged work and run `tx shutdown` in each active workspace first.
Run the installer again to upgrade to the latest stable release.
Then restart `tx watch`.

To pin a version, replace `latest/download` in the URL with `download/v0.1.0`.
Prereleases require their exact version URL.
They do not replace the stable URL.

For automated installs, set `TX_CLI_INSTALL_DIR` to the required directory.
Set `TX_CLI_NO_MODIFY_PATH=1` to leave shell profiles unchanged.
Pass these variables to `sh`, not to `curl`.

[releases]: https://github.com/janbjorge/tx/releases

## Create a small workspace

Run these commands in one shell:

```sh
mkdir tx-demo
cd tx-demo
printf 'Hello, world.\nKeep this line.\n' > greeting.txt
export TX_AGENT=demo
```

This setup writes the initial file directly to disk.
The following `tx` commands stage edits to that existing file.

The current directory is the default workspace root.
The first request starts its daemon.

## Find and read the target

```sh
tx find 'Hello' greeting.txt
tx peek greeting.txt 1..2
```

For this new workspace, `tx` reports `greeting.txt@v1`.
Keep the version with the line numbers.
Line ranges include both endpoints.

## Stage a verified edit

```sh
tx replace greeting.txt@v1 1 --start 'Hello, world.' \
  --intent "change the greeting" <<'EOF'
Hello from tx.
EOF
```

The `--start` anchor checks text on the target line.
The `OK` response confirms the edit and reports the new buffer version.
You do not need another read to confirm success.

## Compare the buffer with disk

```sh
tx diff greeting.txt
cat greeting.txt
```

The diff shows the staged greeting.
The disk file still contains `Hello, world.`.

You can also open a second terminal in `tx-demo` and run `tx watch`.
It shows staged transactions and file changes.
Press `q` to close the view without discarding changes.

## Commit the file

```sh
tx commit greeting.txt
cat greeting.txt
tx status
tx shutdown
```

The disk file now contains `Hello from tx.`.
The workspace has no staged changes.
The last command stops this workspace's daemon.

`tx commit` writes files. It does not create a Git commit.

## Next steps

- Use [review and commit](workflow.md) for undo, partial commits, and export.
- Read [coordinate agents](agents.md) before sharing a workspace.
- Use [recovery](recovery.md) when an edit fails.
