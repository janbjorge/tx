# Watch and editor tools

The watch view lets you review agent activity without polling each file.
Editor tools let you inspect staged content before it reaches disk.

## Open the live view

```sh
tx watch
tx watch --follow worker-a --session review
```

The second command follows one agent and uses a named session.
Use different session names for independent terminal panes.
The default session name is `default`.

| Key | Action |
| --- | --- |
| `j` / `k`, arrow keys | Move the selection. |
| `h` / `l`, `Tab` | Change the active pane. |
| `f` | Toggle follow mode. |
| `v` | Switch between transactions and modified files. |
| `e` | Switch between a net diff and full staged content in files view. |
| `/` | Search. |
| `n` / `N` | Move to the next or previous match. |
| `o` | Open an editor view for the current selection. |
| `u` | Undo the workspace's latest staged transaction. |
| `c` | Commit all staged buffers to disk. |
| `q` | Close the view. |

The selection and agent filter do not limit `u` or `c`.
These keys can affect work from other agents.

In transaction view, `o` compares before and after snapshots for the
selected transaction's first file.
In files view, `o` compares the selected staged file with disk.

Closing the view does not discard staged changes.
The daemon saves the view mode, selection, scroll position, and search.
After a disconnect, the client restores state from a sequenced snapshot.

See [client recovery][reconnect] for the protocol.

## Open an editor preview

```sh
tx open src/main.rs
tx open src/main.rs --editor nvim --line 20
tx open src/main.rs --editor zed --no-diff
```

`tx` writes a staged preview to the system temporary directory.
Neovim and Zed compare that preview with the workspace file by default.
`--no-diff` opens only the preview.
Other editor commands receive only the preview path and ignore `--line`.

Editor selection uses this order:

1. `--editor`
2. `TX_EDITOR`
3. `VISUAL`
4. `EDITOR`

If you configure no editor, `tx` reports an error.
The editor preview is an inspection tool.
Changes to its temporary file do not become `tx` transactions.
Use `tx` commands to change staged content.

## Use Neovim quickfix

Run either command for quickfix output:

```sh
tx status --qf
tx diff --qf
```

Each line has the form `path:line:col: message`.
Load the output in Neovim:

```vim
:cexpr system('tx diff --qf')
```

## Read staged files directly in Neovim

From a repository checkout, install the bundled plugin:

```sh
mkdir -p ~/.local/share/nvim/site/pack/tx/start/tx/plugin
cp editors/nvim/plugin/tx.lua \
  ~/.local/share/nvim/site/pack/tx/start/tx/plugin/tx.lua
```

The plugin adds these commands:

- `:TxFiles` opens the staged-file quickfix list.
- `:TxOpen path` opens staged content in a read-only `tx://` buffer.
- `:TxDiff path` compares that buffer with the disk file.

The `tx://` buffer cannot write staged content to disk.
Use `tx commit` when the reviewed change is ready.

[reconnect]: adr/0009-client-reconnect-recovers-state-from-sequenced-snapshots.md
