---
name: tx
description: >-
  Edit files through the tx transactional CLI instead of direct disk writes.
  Use when editing files in a tx workspace, running parallel agents,
  supervising edits with tx watch, or exporting patch tarballs.
---

# Help a person complete a change with tx

`tx` stages text edits in a local daemon.
Source files stay unchanged until `tx commit` writes them.
Export creates patches without replacing the staged source files.

## Follow the requested workflow

Start from the person's intended result and requested delivery state.
Keep edits staged when the person asks to review them before disk writes.
Commit the required files when the task includes implementation and testing.
Do not add an approval step that the request does not require.

Use a short `--intent` to explain why each change is needed.
Group related operations with `tx batch` when they must succeed together.
The batch is atomic in memory, not across disk files at commit.

## Read and edit the intended text

Use `tx find '<regex>' [path...]` to locate the target.
Its output includes `path@vN` and matching line numbers.
Use `tx peek <path> <start..end>` to read the exact lines.
Search output is trimmed and clipped; do not copy it as file content.

Keep the version together with the coordinates from that read.
Submit the edit with that version and suitable text anchors.
For example, this replacement assumes the target came from version `1`.

```sh
tx replace path@v1 10..15 --start 'fn run' --end '}' \
  --intent "simplify the run function" <<'EOF'
fn run() {}
EOF
```

The `OK` response confirms acceptance and reports the new range and version.
Do not read again only to confirm that the edit succeeded.
Use `tx diff` when you need to review the resulting change.
Acceptance does not prove code correctness.

Unrelated edits can move the target without invalidating the saved
coordinates.
`tx` rebases those coordinates across later changes.
Overlapping versioned edits conflict instead.
Use the new version and coordinates for text that you already changed.

## Choose the operation that fits

Use `replace`, `insert`, `delete`, or `move` for spans and structural blocks.
Block kinds are `indent`, `brace`, `bracket`, `paren`, and `para`.
The selector format is `<kind>:<line>`.
These selectors use text structure, not programming-language semantics.

Anchors use text that the target line contains.
`--start` and `--end` check span boundaries; `--match` checks a block or
insertion anchor.
A missed anchor adjusts only to a unique match within two lines.
That adjustment cannot bypass an overlapping change.

Use `tx sub` for per-line regular-expression substitution.
Set `--expect` when you know the required total across the target files.
A missing match or an incorrect total rejects the transaction.
Without `--span`, substitution uses current content and ignores `@vN`.
Use a versioned target with `--span` for version-based range checks.

New files need an initial disk entry before `tx` can edit them.
Create an empty file only at a new path; never truncate an existing file.
Then use `tx insert path@v1 before:1 --raw` for its initial staged content.
This setup step changes disk outside `tx`.

## Preserve work during recovery

For an edit conflict, read the returned current lines and buffer version.
Check the other transaction's intent before preparing a new edit.
Ask the person only if the intended result remains unclear.
Exit code `2` can also mean invalid CLI syntax, so read the error text.

Exit code `4` means the disk file changed externally.
Inspect and preserve needed staged work before running `tx reload <path>`.
Reload discards staged content for the selected files.
A multi-file staged transaction requires all its files in the reload request.
Reapply the required change against the new buffer version.

`tx undo [tx_id]` reverses only the latest staged transaction.
Undo newer staged transactions first, even for separate files.
Undo cannot reverse committed writes.
Reloads or newer committed changes to the same file can also block undo.

Undo advances the buffer version but does not print that version.
Run `tx peek` before editing the restored text again.
Use the new coordinates and version from that read.

## Share the workspace and finish clearly

Set the same absolute `TX_ROOT` for all participants.
Set `TX_AGENT=<name>` or use `--agent <name>` to identify your work.
An actor name does not reserve files or isolate a commit.

Builds and tests read disk, not staged buffers.
Run `tx commit [path...]` before testing the requested change.
A path-limited commit includes every agent's staged edits in those files.
Review shared files before committing them.
After a partial I/O failure, inspect status and disk before retrying.

At handoff, explain the result and which checks you ran.
State whether changes remain staged, reached disk, or became an exported
patch.
Report any remaining work or unverified behavior.
A `tx commit` is not a Git commit.

## Get details when needed

Run `tx <command> --help` for flags, examples, and the batch JSON schema.
Use `tx status`, `tx diff`, or `tx open <path>` for review.
Add `--qf` to status or diff for editor quickfix output.
Read [enforcement hooks](references/hooks.md) for optional host integration.
The [human guide][guide] explains the complete review and test workflow.

[guide]: https://janbjorge.github.io/tx/workflow.html
