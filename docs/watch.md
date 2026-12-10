# Watch and editor tools

An agent can make many small edits while you review one change.
`tx watch` shows that work as it happens, without repeated status commands.
You can inspect each transaction or the combined result in a file.
Editor previews give you a familiar view before a commit writes the change
to disk.

## Open the live view

Run this command from the workspace:

```sh
tx watch
```

The transaction view shows who changed each file and why.
Press `v` to see modified files instead.
Press `e` in files view to switch from the net diff to full staged content.
This view helps you check the result after several edits to the same file.

Follow an agent named `worker-a` with a named review session:

```sh
tx watch --follow worker-a --session review
```

`--follow` filters activity by the exact actor name.
Full staged content still includes other agents' changes in the selected
file.
Use different session names when separate terminal panes need independent
view state.
The default session name is `default`.

| Key | Action |
| --- | --- |
| `j` / `k`, up / down | Move the selection or scroll the active pane. |
| `h` / `l`, left / right, `Tab` | Change the active pane. |
| `d` / `u`, `PageDown` / `PageUp`, `Ctrl-d` / `Ctrl-u` | Scroll the content pane a page. |
| `g` / `G`, `Home` / `End` | Go to the start or end of the active pane. |
| `f` | Toggle follow mode. |
| `s` | Show or hide the script that made each transaction (transaction view). |
| `v` | Switch between transactions and modified files. |
| `e` | Switch between a net diff and full staged content in files view. |
| `/` | Enter a search query. Press `Enter` to search. |
| `Esc` | Clear the search. |
| `n` / `N` | Move to the next or previous match. |
| `o` | Open an editor view for the current selection. |
| `U` | Ask to undo the newest staged transaction in the list. Press `y` to confirm. |
| `c` | Ask to commit all staged buffers to disk. Press `y` to confirm. |
| `q`, `Ctrl-c` | Close the view. |

The prompt for `U` names the newest staged transaction.
It skips committed and reverted transactions.
With an agent filter, `U` only shows a message.
The filter can hide the newest staged transaction, and undo targets that one.
Any key other than `y` cancels the prompt.
If an agent adds a newer transaction before you press `y`, the undo
fails and the status line shows the reason.
The status line also shows each request error.
The agent filter does not limit `c`.
`c` commits the staged buffers of every agent.
Use `tx commit src/main.rs` outside the view when you want to commit only
that file.
A file commit still includes every agent's staged changes in that file.

With Neovim or Zed configured, `o` opens a comparison.
In transaction view, it compares before and after snapshots for the
transaction's first file.
In files view, it compares the selected staged file with disk.
Other editors open only the after snapshot or staged preview.

Closing the view does not discard staged changes.
The daemon saves the view mode, selection, scroll positions, search, and
follow state.
Reopen the same session to restore its saved view.
After a disconnect, the client reconnects and restores the current
workspace view from a sequenced snapshot.
The [client recovery protocol](architecture.md#recover-a-live-client)
explains how this avoids missed updates.

## Help a human review your work

Use `--agent worker-a` or `TX_AGENT=worker-a` to keep a stable actor name.
Record a short reason with `--intent` when you submit an edit.
These details let the human follow your work and understand each
transaction.
When you hand off a change, identify the affected files and whether the
change remains staged.

## Open an editor preview

Suppose `src/main.rs` has staged changes in the workspace.
Open its staged content with your configured editor:

```sh
tx open src/main.rs
```

Choose an editor explicitly when needed:

```sh
tx open src/main.rs --editor nvim --line 20
tx open src/main.rs --editor zed --no-diff
```

`tx` writes the staged preview to the system temporary directory.
Neovim and Zed compare it with the workspace file by default.
If the disk file is absent, they open only the preview.
`--no-diff` also opens only the preview.
Neovim supports `--line` in either mode.
Zed uses `--line` only when it opens without a diff.

The explicit `--editor` value takes priority.
Otherwise, `tx` checks `TX_EDITOR`, then `VISUAL`, then `EDITOR`.
It uses the first nonempty value and reports an error if none exists.
Other editor commands receive only the preview path and ignore `--line`.

Changes to the temporary preview do not become `tx` transactions.
Saving the workspace side of an editor diff writes directly to disk.
Use `tx exec` when you want changes to remain staged.

## Use Neovim quickfix

Quickfix output helps you move through staged files or changed lines.
Use `status` for a file list, or `diff` for change locations:

```sh
tx status --qf
tx diff --qf
```

Each line has the form `path:line:col: message`.
Load the change locations in Neovim:

```vim
:cexpr system('tx diff --qf')
```

## Read staged files directly in Neovim

The bundled plugin opens staged content without a temporary editor file.
Install the plugin from a repository checkout:

```sh
mkdir -p ~/.local/share/nvim/site/pack/tx/start/tx/plugin
cp editors/nvim/plugin/tx.lua \
  ~/.local/share/nvim/site/pack/tx/start/tx/plugin/tx.lua
```

Run `:TxFiles` to open the staged-file quickfix list.
Use `:TxOpen path` to open staged content in a read-only `tx://` buffer.
Use `:TxDiff path` to compare that buffer with the disk file.

For example, `:TxDiff src/main.rs` shows the proposed file beside its disk
content.
The plugin's preview buffers cannot write staged content to disk.
Use `tx commit` to write the reviewed change.
