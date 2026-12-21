# Install and try tx

Try `tx` in five minutes: stage an edit, compare it with disk, then write
it. You need no coding agent and no Git repository.

## Install

Prebuilt binaries support macOS and Linux on ARM64 and x86-64. On Windows,
use WSL2. You need no Rust and no administrator access.

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
export PATH="$HOME/.local/bin:$PATH"
tx --version
```

If your shell cannot find `tx`, run the `export` line or open a new
terminal. To build from source, use Rust `1.100.1`:

```sh
cargo install --locked --git https://github.com/janbjorge/tx tx-cli
```

### Upgrade or pin a version

To upgrade, run the installer again and restart `tx watch`. To pin a
version, replace `latest/download` in the URL with `download/v0.12.0`.
For state from an older `tx`, read [recovery](recovery.md) first.
For automated installs, set `TX_CLI_INSTALL_DIR` or
`TX_CLI_NO_MODIFY_PATH=1` on `sh`, not on `curl`.

### Use tx in Claude Code

Install the binary first. The plugin adds the `tx` skill and hooks.

```sh
claude plugin marketplace add janbjorge/tx
claude plugin install tx@tx
```

Restart Claude Code to load the plugin.

### Use tx in other coding agents

The [`skills`][skills] CLI supports OpenCode, Codex, Cursor, and others:

```sh
npx skills add janbjorge/tx
```

This copies the skill to `.agents/skills/tx/`. Add `-g` to install for your
user. Start a new agent session to load it. For hooks, read
[enforcement hooks][hooks].

## Create a small workspace

Use a new directory, so the example does not touch your project.

```sh
mkdir tx-demo
cd tx-demo
tx init
printf 'Hello, world.\nKeep this line.\n' > greeting.txt
export TX_AGENT=demo
```

`tx init` creates `.tx/` for the staged text. `TX_AGENT` names
your edits in the log. See [global options](commands.md#global-options).

## Find and read the target

```sh
tx find 'Hello' greeting.txt
tx peek greeting.txt 1..2
```

`tx` reports `greeting.txt@v1`. The [version][version] `v1` goes with the
line numbers into your edit.

## Stage a verified edit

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

`target` selects the span you read. `first` and `last` check its text.
`with` gives the new text. `OK` means `tx` accepted the program. The file on
disk keeps its original content.

## Compare the buffer with disk

```sh
tx diff greeting.txt
cat greeting.txt
```

The diff removes `Hello, world.` and adds `Hello from tx.`. The disk file
still holds `Hello, world.`. For a live view, run `tx watch` in a second
terminal ([details](watch.md#open-the-live-view)).

## Commit the file

```sh
tx commit greeting.txt
cat greeting.txt
tx status
```

The disk file now holds `Hello from tx.`. `dirty: 0` means no buffer differs
from disk. `tx commit` does not create a Git commit.

## Use the same cycle in your project

The [workflow guide](workflow.md) covers undo, selective commits, and patches.
The [agent guide](agents.md) shows how an agent prepares work for you.
If an edit fails, read [recovery](recovery.md).

[skills]: https://github.com/vercel-labs/skills
[hooks]: https://github.com/janbjorge/tx/blob/main/.agents/skills/tx/references/hooks.md
[version]: concepts.md#why-line-numbers-need-a-version
