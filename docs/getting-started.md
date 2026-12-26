# Install and try tx

Try `tx` in five minutes: stage an edit, compare it with disk, then write
it. You need no coding agent and no Git repository.

## Install

Two commands set up `tx` for you and your coding agents. The first
installs the binary. The second uses the [`skills`][skills] CLI to add
the `tx` skill to the agents you pick, such as Claude Code, Codex,
Cursor, or OpenCode.

```sh
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/janbjorge/tx/releases/latest/download/tx-cli-installer.sh \
  | sh
npx skills add janbjorge/tx -g
```

Prebuilt binaries cover macOS and Linux on ARM64 and x86-64. On Windows,
use WSL2. You need no Rust and no administrator access. The `skills` CLI
needs Node.js 22.20 or later.

Open a new terminal, or run `export PATH="$HOME/.local/bin:$PATH"`,
then check with `tx --version`. Start a new agent session to load the
skill. Leave out `-g` to add the skill to the current project only.

### Upgrade

Run the installer again, then `npx skills update`. An old skill can teach
commands that the new `tx` refuses. If you use the Claude Code plugin,
update the plugin instead of the skill:

```sh
claude plugin marketplace update tx
claude plugin update tx@tx
```

Then start a new agent session. Restart `tx watch` if it runs. If `tx`
refuses the old state, read
[recovery](recovery.md#replace-the-state-of-another-tx-version).

### Install by hand

Use these steps when you cannot run the commands above, or when you want
more control.

- Build from source with Rust `1.100.1`:
  `cargo install --locked --git https://github.com/janbjorge/tx tx-cli`.
- Pin a version: replace `latest/download` in the installer URL with
  `download/v0.19.0`.
- Script an install: set `TX_CLI_INSTALL_DIR` or
  `TX_CLI_NO_MODIFY_PATH=1` on `sh`, not on `curl`.
- Add the skill without Node.js: copy `.agents/skills/tx/` from this
  repository or a release archive into your agent's skills directory.

For enforcement hooks in Claude Code, install the plugin instead of the
`skills` command. It adds the same skill plus the hooks:

```sh
claude plugin marketplace add janbjorge/tx
claude plugin install tx@tx
```

For hooks in other agents, read [enforcement hooks][hooks].

## Create a small workspace

Use a new directory, so the example does not touch your project.

```sh
mkdir tx-demo
cd tx-demo
tx init
printf 'Hello, world.\nKeep this line.\n' > greeting.txt
export TX_AGENT=demo
```

`tx init` creates `.tx/` for the staged text. `TX_AGENT` sets the actor
name that the log records for your edits. See
[global options](commands.md#global-options).

## Find and read the target

```sh
tx find 'Hello' greeting.txt
tx peek greeting.txt:1-2
```

`tx` reports `greeting.txt@v1` and the numbered lines. Copy the lines that
you want to change into your edit, without the numbers.

## Stage a verified edit

```sh
tx exec --intent "change the greeting" <<'TX'
replace(
    file="greeting.txt",
    old=r"""
Hello, world.
""",
    new=r"""
Hello from tx.
""",
)
TX
```

`old` quotes the line that you read. `new` gives the new text. `OK` means
`tx` accepted the program. The file on disk keeps its original content.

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
