# tx

[![CI](https://github.com/janbjorge/tx/actions/workflows/ci.yml/badge.svg)](https://github.com/janbjorge/tx/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](rust-toolchain.toml)

`tx` is a file-agnostic transactional file editor for coding agents and
humans, written in Rust. It stages verified edits in daemon RAM and leaves
files on disk untouched until you run `tx commit` or `tx export`.

## Why tx

- **RAM-first transactions**: A local daemon holds all file buffers in RAM.
  Disk stays clean until you commit or export patches.
- **Verified spans and universal blocks**: Edits check buffer versions
  (`@vN`) and line prefixes before they apply. `tx` uses zero AST parsers.
- **Concurrent agent rebasing**: Multiple agents edit the same file safely.
  The daemon rebases non-overlapping line deltas automatically.
- **Live human supervision**: Run `tx watch` in another pane to inspect agent
  focus, review live diffs, and undo or commit with one key.
- **Atomic commits and patch bundles**: `tx commit` writes files with atomic
  renames. `tx export --tar` builds `git am`-ready patch tarballs.

## Install

Install from GitHub with Cargo:

```sh
cargo install --git https://github.com/janbjorge/tx tx-cli
```

Or build from a local checkout:

```sh
git clone https://github.com/janbjorge/tx.git
cd tx
just install
```

`tx` requires Rust `1.100.1` or newer (see `rust-toolchain.toml`).

## Quick start

1. Find target lines and buffer versions:

```sh
tx find 'fn run' src/
```

2. Inspect a narrow line range or structural block:

```sh
tx peek src/lib.rs 10..40
tx peek src/lib.rs --block brace:12
```

3. Stage a verified replacement in RAM:

```sh
tx replace src/lib.rs@v1 12..18 --start 'fn run' --end '}' \
  --intent "simplify run" <<'EOF'
fn run() -> i32 {
    0
}
EOF
```

4. Review staged diffs and status:

```sh
tx status
tx diff
```

5. Write staged buffers to disk, or export a patch bundle:

```sh
tx commit
tx export --tar changes.tar.gz
```

## Commands

| Command | Description |
| --- | --- |
| `tx find <regex> [paths...]` | Search files and return `path@vN:line` hits. |
| `tx peek <path> [span] [--block <sel>]` | Read a line span or structural block. |
| `tx replace <target> [span] [--block <sel>]` | Replace a verified span from stdin. |
| `tx insert <target> <before\|after:N>` | Insert stdin text at a verified anchor. |
| `tx delete <target> [span] [--block <sel>]` | Delete a verified span or block. |
| `tx move <target> ... --to <dst> --to-pos <pos>` | Move a span within or across files. |
| `tx batch [--intent <text>]` | Apply atomic multi-file JSON ops from stdin. |
| `tx status [--json]` | Show dirty buffers and staged transaction counts. |
| `tx log [--limit N] [--by <actor>] [--json]` | Show the transaction log. |
| `tx agents [--json]` | List actors and their staged or committed changes. |
| `tx diff [path] [--tx N] [--by <actor>]` | Print unified diffs of staged edits. |
| `tx undo [tx_id]` | Revert the latest or specified staged transaction. |
| `tx commit [paths...]` | Write staged buffers to disk atomically. |
| `tx export [--patch \| --tar <file>] [--by <actor>]` | Export unified diff or `.tar.gz` patches. |
| `tx reload [paths...]` | Reload one or more buffers from disk. |
| `tx watch [--follow <actor>]` | Open the live `ratatui` supervision TUI. |
| `tx hook [--enforce]` | Guard hook that redirects agent edits to `tx`. |
| `tx shutdown` | Stop the background daemon for this workspace. |

Run `tx <command> --help` for full flags, examples, and the `tx batch` JSON
schema.

### Block selectors

Use `--block <kind>:<line>` on `peek`, `replace`, `delete`, or `move`:

- `indent:<line>`: Indentation block (Python, YAML, Markdown lists).
- `brace:<line>`: Matching `{ ... }` block.
- `bracket:<line>`: Matching `[ ... ]` block.
- `paren:<line>`: Matching `( ... )` block.
- `para:<line>`: Blank-line delimited paragraph.

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Command succeeded. |
| `2` | Conflict or checksum mismatch. Output includes the current viewport. |
| `3` | Invalid arguments or I/O error. |
| `4` | File changed on disk since load. Inspect with `tx diff` or `tx reload`. |

## Live watch TUI

Start `tx watch` in a terminal pane next to your agents:

```sh
tx watch
tx watch --follow agent-a
```

Keybindings:

- `j` / `k` or arrows: Move selection or scroll the focused pane.
- `h` / `l` or `Tab`: Switch focus between transactions and diff.
- `/` then `n` / `N`: Search diff lines and transactions with regex.
- `f`: Toggle auto-follow on the latest transaction.
- `u`: Undo the selected staged transaction.
- `c`: Commit staged buffers to disk.
- `q`: Quit `tx watch`.

## Multi-agent setup and hooks

Give each agent a distinct identity with `TX_AGENT` or `--agent`, and pass
`--intent` on every edit:

```sh
export TX_AGENT=refactor-bot
tx replace src/lib.rs@v1 --block brace:10 --match 'fn run' \
  --intent "remove dead branch" <<'EOF'
fn run() {}
EOF
```

To redirect built-in agent edit tools to `tx` on existing files, set
`TX_ENFORCE=1` and register `tx hook`. See
[`.agents/skills/tx/references/hooks.md`](.agents/skills/tx/references/hooks.md)
for Claude Code, Cursor, Codex CLI, Gemini CLI, GitHub Copilot CLI, and
OpenCode configs.

## Architecture

`tx` follows a hexagonal crate layout enforced by `scripts/check_layers.py`:

| Crate | Role |
| --- | --- |
| `tx-domain` | Pure synchronous domain: buffers, blocks, rebasing, protocol. |
| `tx-app` | Synchronous workspace use cases and the `FileStore` port trait. |
| `tx-daemon` | Async Unix socket daemon, event bus, and client transport. |
| `tx-tui` | Live human TUI built with `ratatui` (`tx watch`). |
| `tx-cli` | Thin `tx` CLI composition root and `tx hook` guard. |

Settled design choices live in [`docs/adr/README.md`](docs/adr/README.md).

## Development

Run the local verification gates with `just`:

```sh
just fmt --check # Check rustfmt formatting
just lint        # Run clippy with warnings denied
just layers      # Verify hexagonal crate boundaries
just test        # Run all workspace tests
just check       # Run all four gates
```

## License

`tx` is licensed under the [MIT License](LICENSE).
