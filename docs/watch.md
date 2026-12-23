# Watch the live view

An agent can make many small edits while you review.
`tx watch` shows that work live, so you do not rerun status commands.

## Open the live view

```sh
tx watch
```

The left pane is a timeline, newest first: reads, refused programs (`✗`),
staged transactions, commits (`✓`), and undos (`↶`). The right pane shows
the diff of the selected transaction, or the reply to a refused program.
Several agents get one line each in a strip.

Follow one agent in a named session:

```sh
tx watch --follow worker-a --session review
```

`--follow` matches the exact actor name. Give each pane its own
`--session` name.

| Key | Action |
| --- | --- |
| `j` / `k`, `h` / `l`, `Tab` | Move the selection or change pane. |
| `d` / `u`, `PageDown` / `PageUp` | Scroll the content pane a page. |
| `g` / `G`, `Home` / `End` | Go to the start or end of the pane. |
| `f` | Toggle follow mode. |
| `e` | Show only transactions, or every event. |
| `1`-`5`, `0` | Show one agent from the strip, or all with `0`. |
| `s` | Show or hide the program behind each transaction. |
| `/`, `n` / `N` | Search (`Enter` runs it, `Esc` clears it), then jump between matches. |
| `U` | Undo the newest staged transaction. Press `y` to confirm. |
| `c` | Commit all staged buffers. Press `y` to confirm. |
| `q`, `Ctrl-c` | Close the view. |

## Undo and commit from the view

With an agent filter, `U` only shows a message, because the filter can
hide the newest transaction. If an agent first stages a newer one in the
same file, the undo fails and the status line shows why.

The agent filter does not limit `c`. It commits the staged buffers of
every agent. To commit one file, run `tx commit src/main.rs` outside the
view. See [finish or recover](commands.md#finish-or-recover).

## Close and reopen

When you close the view, tx keeps staged changes. Reopen the same
session to restore your selection, search, and filters. See the
[client recovery protocol](architecture.md#recover-a-live-client).

## Help a human review your work

Keep a stable actor name and add `--intent` to each edit. When you hand
off, name the affected files and say whether the change is still staged.
See [share the same workspace](agents.md#share-the-same-workspace).
