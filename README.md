# tx

[![CI](https://github.com/janbjorge/tx/actions/workflows/ci.yml/badge.svg)](https://github.com/janbjorge/tx/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](rust-toolchain.toml)

A transactional file editor for coding agents and humans, written in Rust.

Coding agents normally write straight to disk. Parallel agents overwrite each
other, broken refactors leave dirty working trees, and you only see the
damage after the fact.

`tx` puts a local daemon in front of your files. Agents stage verified edits
in RAM while your disk stays untouched. You watch every edit live in
`tx watch`, undo bad changes with one key, and commit only when ready.

## Highlights

- **Disk stays clean**: All edits live in daemon RAM until you run
  `tx commit` or `tx export`.
- **Safe parallel agents**: Multiple agents can edit the same file at once.
  `tx` tracks buffer versions and rebases non-overlapping line changes.
- **Works on any file**: Edits target verified line spans and structural
  blocks (braces, brackets, parens, indentation, paragraphs) with zero AST
  parsers.
- **Low token cost**: Each edit confirms itself in a few lines. An anchor
  that is one or two lines off snaps to the correct line. `tx sub` renames
  across files in one transaction.
- **Live terminal UI**: Run `tx watch` in a side pane to follow agent focus,
  search diffs, undo (`u`), or commit (`c`).
- **Git-friendly export**: Ship staged work as a unified diff or a `.tar.gz`
  of numbered `git am` patches without touching your working tree.

## Install

Install with Cargo from GitHub:

```sh
cargo install --git https://github.com/janbjorge/tx tx-cli
```

Or build from a local checkout:

```sh
git clone https://github.com/janbjorge/tx.git
cd tx
just install
```

Requires Rust `1.100.1` or newer (see `rust-toolchain.toml`).

## Try it out

Open `tx watch` in one terminal pane:

```sh
tx watch
```

In another pane, stage an edit and commit it:

```sh
# 1. Find a target and its buffer version
tx find 'fn main' src/

# 2. Read a narrow slice
tx peek src/main.rs 1..20

# 3. Stage a verified change in RAM (disk is still untouched)
tx replace src/main.rs@v1 1..3 --start 'fn main' --end '}' \
  --intent "greet user" <<'EOF'
fn main() {
    println!("hello from tx");
}
EOF

# 4. Write to disk (run `tx diff` first if you want a full review)
tx commit
```

Each edit prints one `OK` line with the new line range and line counts,
then the lines at the edges of the new text:

```text
OK tx#1 src/main.rs@v2 1..3 (+3 -3, rebased +0)
1|fn main() {
  ... (1 lines)
3|}
```

Add `--diff` to an edit command to print the full diff instead. For a
rename or a small in-line change, use a regex substitution:

```sh
tx sub 'old_name' 'new_name' src/main.rs src/lib.rs --expect 4
```

Line numbers that you read at `path@vN` stay valid after later edits to
other lines. The daemon rebases them.

To undo a staged edit before it hits disk, press `u` in `tx watch` or run
`tx undo`.

## Supervising agents with `tx watch`

`tx watch` connects to the workspace daemon and shows agent activity in real
time:

- **Follow mode (`f`)**: Track the latest transaction automatically, or filter
  to one agent with `tx watch --follow <name>`.
- **View modes (`v`, `e`)**: Press `v` to switch between the transaction
  stream and modified files with net diffs. Press `e` in files view to toggle
  between the net diff and the full staged file.
- **Navigation**: Move with `j`/`k` or arrow keys, switch panes with
  `h`/`l` or `Tab`, and search with `/` (`n`/`N` for matches).
- **Editor handoff (`o`)**: Press `o` to diff the selected staged file in
  Neovim (`nvim -d`), Zed (`zed --diff`), or `$TX_EDITOR`/`$VISUAL`/`$EDITOR`.
  `tx` writes the staged preview to your system temp directory so the
  workspace disk stays untouched. You can also run
  `tx open <path> [--editor <cmd>] [--line <N>] [--no-diff]` from a shell.
- **Quickfix output (`--qf`)**: Run `tx diff --qf` or `tx status --qf` to emit
  Vim/Neovim quickfix lines (`path:line:col: message`). Load them directly in
  Neovim with `:cexpr system('tx diff --qf')`.

For direct Neovim inspection, install `editors/nvim/plugin/tx.lua` in your
Neovim runtime path. It adds these commands:

For example:

```sh
mkdir -p ~/.local/share/nvim/site/pack/tx/start/tx/plugin
cp editors/nvim/plugin/tx.lua \
  ~/.local/share/nvim/site/pack/tx/start/tx/plugin/tx.lua
```

- `:TxFiles` opens the staged-file quickfix list.
- `:TxOpen path` opens a read-only `tx://` buffer from daemon RAM.
- `:TxDiff path` compares the staged `tx://` buffer with the disk file.

The `tx://` buffer is read-only. Neovim cannot write staged content to disk.

- **One-key actions**: Press `u` to undo a staged transaction, `c` to commit
  staged buffers to disk, or `q` to quit.
- **Reconnect and sessions (`--session`)**: `tx watch` saves your view mode,
  selection, scroll position, and search query in the daemon. Close the
  terminal or restart the daemon, then run `tx watch` to restore your view.
  Pass `--session <name>` to keep independent views across multiple panes.

## Using `tx` with coding agents

`tx` is a plain CLI binary with no MCP server overhead. Point your agent to
[`llms.txt`](llms.txt) for the agent doc index, or install the bundled skill
in [`.agents/skills/tx/SKILL.md`](.agents/skills/tx/SKILL.md). Agents can
also run `tx --help` and `tx <command> --help` for live flags and examples.
Agents do not need `tx diff` or a second `tx peek` after an edit. The `OK`
output is the confirmation.

If you want to block built-in file-edit tools and redirect agents to `tx` on
existing files, set `TX_ENFORCE=1` and configure `tx hook`. Copy-paste
configs for Claude Code, Cursor, Codex CLI, Gemini CLI, GitHub Copilot CLI,
and OpenCode live in
[`.agents/skills/tx/references/hooks.md`](.agents/skills/tx/references/hooks.md).

## Architecture and development

`tx` uses a hexagonal Rust workspace (`tx-domain`, `tx-app`, `tx-daemon`,
`tx-tui`, `tx-cli`) checked by `scripts/check_layers.py`. Settled design
decisions live in [`docs/adr/README.md`](docs/adr/README.md).

Run all local checks with `just`:

```sh
just check   # format, clippy, layer boundaries, and tests
```

## License

MIT. See [LICENSE](LICENSE).
