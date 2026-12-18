# Watch and editor tools

An agent can make many small edits while you review one change.
`tx watch` shows that work as it happens, without repeated status commands.
You can inspect each transaction as it arrives.
Editor previews give you a familiar view before a commit writes the change
to disk.

## Open the live view

Run this command from the workspace:

```sh
tx watch
```

The timeline on the left shows each agent's work as it happens, newest
first: reads (`peek`, `find`), refused programs (`✗`), staged
transactions, commits (`✓`), and undos (`↶`).
Each row shows how long ago it happened.
A pause of a minute or more shows as a gap line.
The header shows the staged count and the refused count.
With one agent it also shows how long that agent has been idle.
With more agents, a strip under the header has one line per agent: its
idle time, staged and refused counts, and newest event.
Its refused count turns red while the agent has refusals since its
last edit.
The right pane follows the selected row: the diff of a transaction, or
the whole reply that a refused program got.

Follow an agent named `worker-a` with a named review session:

```sh
tx watch --follow worker-a --session review
```

`--follow` filters activity by the exact actor name.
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
| `e` | Show only transactions, or every event again. |
| `1`-`5`, `0` | Show only the agent on that line of the strip, or every agent with `0`. |
| `s` | Show or hide the script that made each transaction. |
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
`tx commit src/main.rs` refuses a file that holds another actor's edits.
Add `--all` to write every actor's staged changes in that file.

With Neovim or Zed configured, `o` compares before and after snapshots of
the selected transaction's first file.
Other editors open only the after snapshot.

Closing the view does not discard staged changes.
The state database saves the selection, scroll position, search, follow
state, and the `e` filter.
Events saved before tx kept times show `-` as their age.
Reopen the same session to restore its saved view.
The view reads new events every 100 ms.
After a failed read or missed events, it restores the current workspace
view from a sequenced snapshot.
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
The plugin runs tx as the actor in `TX_AGENT`, or as `nvim` when it is
not set.

For example, `:TxDiff src/main.rs` shows the proposed file beside its disk
content.
The plugin's preview buffers cannot write staged content to disk.
Use `tx commit` to write the reviewed change.
