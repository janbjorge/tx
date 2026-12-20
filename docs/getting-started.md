# Install and try tx

This example lets you prepare a change without changing the original file.
You will read a greeting, stage new text, and compare the two versions.
Then you will write the change to disk.
You do not need a coding agent or a Git repository.

## Install

Prebuilt binaries support macOS and Linux on ARM64 and x86-64.
You do not need Rust or administrator access.
On Windows, use WSL2. `tx` does not support native Windows.
Run the installer in your terminal.

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
export PATH="$HOME/.local/bin:$PATH"
tx --version
```

The installer puts `tx` in `~/.local/bin` and updates your shell profile.
The second command makes it available in the current shell.
For fish, use `fish_add_path "$HOME/.local/bin"` instead.
The last command prints the installed version.
If your shell cannot find `tx`, open a new terminal.
You can also check it with `~/.local/bin/tx --version`.

[GitHub Releases][releases] provides archives and separate SHA-256 checksum
files.
The archives include the agent skill.
The shell installer installs only the binary and shell setup files.

You can also install from source with Rust `1.100.1`.

```sh
cargo install --locked --git https://github.com/janbjorge/tx tx-cli
```

### Upgrade or pin a version

Each `tx` command runs in its own process.
Thus an upgrade takes effect at the next command.
Run the installer again to get the latest stable release.
Then restart `tx watch` if you use it.
A new `tx` upgrades the state of tx 0.10.
For state from an older `tx`, read [recovery](recovery.md) before you upgrade.

For a fixed version, replace `latest/download` in the URL with
`download/v0.12.0`.
Use the exact version URL for a prerelease.
A prerelease does not replace the stable URL.

For automated installs, set `TX_CLI_INSTALL_DIR` to the required directory.
Set `TX_CLI_NO_MODIFY_PATH=1` to leave shell profiles unchanged.
Pass these variables to `sh`, not to `curl`.

### Use tx in Claude Code

Install the `tx` plugin. It adds the `tx` skill and the agent hooks.

```sh
claude plugin marketplace add janbjorge/tx
claude plugin install tx@tx
```

Restart Claude Code to load the plugin.
The plugin does not install `tx`, so install the binary first.

### Use tx in other coding agents

Install the `tx` skill with the [`skills`][skills] CLI.
It supports OpenCode, Codex, Cursor, and many other agents.
It needs Node.js 22.20 or later.
Run it in your project directory:

```sh
npx skills add janbjorge/tx
```

The command copies the skill to `.agents/skills/tx/` in the project.
It also writes `skills-lock.json`, which records the installed version.
Add `-g` to install the skill for your user instead.
Set `DISABLE_TELEMETRY=1` to turn off the usage telemetry of `skills`.
Start a new agent session to load the skill.
In Gemini CLI and GitHub Copilot CLI, you can run `/skills reload`
instead.
To add hooks for these agents, read [enforcement hooks][hooks].

[skills]: https://github.com/vercel-labs/skills
[hooks]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/references/hooks.md

## Create a small workspace

Use a new directory so the example does not affect your project.
Run the following commands in one shell.

```sh
mkdir tx-demo
cd tx-demo
tx init
printf 'Hello, world.\nKeep this line.\n' > greeting.txt
export TX_AGENT=demo
```

These setup commands create a workspace and the original file on disk.
The following edits use `tx` to change that existing file.
`TX_AGENT` gives the edits a name in the transaction log.

`tx init` makes the current directory a workspace root.
It creates a `.tx/` directory, which holds the staged text for this workspace.
A `tx` command uses the nearest `.tx/` directory at or above its current
directory.
Outside a workspace, a `tx` command fails with exit code 2.

## Find and read the target

Find the greeting, then read the file's two lines.

```sh
tx find 'Hello' greeting.txt
tx peek greeting.txt 1..2
```

In this new workspace, `tx` reports `greeting.txt@v1`.
The `v1` identifies the buffer version that supplied these line numbers.
Keep that version with the line numbers for the edit.
The range `1..2` includes both lines.

`find` helps you locate text, but it can shorten the displayed matches.
`peek` shows the exact lines you need to edit.

## Stage a verified edit

Replace the first line with a new greeting.
Write the change as a short program.

```sh
tx exec --intent "change the greeting" <<'TX'
replace
  file
    | greeting.txt@v1
  target
    | lines 1..1
  first
    | Hello, world.
  last
    | Hello, world.
  with
    | Hello from tx.
end
TX
```

The statement names the file and the version from your read.
The `target` field selects the span that you read.
The `first` and `last` fields check that the span contains the expected
text.
The `with` field gives the new text.
The intent explains the change in the transaction log.
The `OK` response confirms that `tx` accepted the program.
It also reports the new buffer version.
The source file on disk still has its original content.

## Compare the buffer with disk

Review the proposed change, then read the disk file.

```sh
tx diff greeting.txt
cat greeting.txt
```

The diff removes `Hello, world.` and adds `Hello from tx.`.
The disk file still contains `Hello, world.` followed by `Keep this line.`.

For a live view, open a second terminal in `tx-demo` and run `tx watch`.
The view shows staged transactions and file changes.
Press `q` to close it without discarding changes.

## Commit the file

Write the reviewed change and check the result.

```sh
tx commit greeting.txt
cat greeting.txt
tx status
```

The disk file now contains `Hello from tx.` followed by `Keep this line.`.
The status reports `dirty: 0`, which means no buffer differs from disk.

`tx commit` writes files; it does not create a Git commit.
In a real project, this is when builds and tests can read the changed text.

## Use the same cycle in your project

The [workflow guide](workflow.md) explains how to undo, commit selected
files, and send a patch.
The [agent guide](agents.md) shows how an agent can prepare work for you.
If an edit fails, read [recovery](recovery.md) before you retry it.

[releases]: https://github.com/janbjorge/tx/releases
