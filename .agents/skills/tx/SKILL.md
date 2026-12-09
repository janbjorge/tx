---
name: tx
description: >-
  Edit files through the tx transactional CLI instead of direct disk writes.
  Use when editing files in a tx workspace, running parallel agents,
  supervising edits with tx watch, or exporting patch tarballs.
---

# tx

`tx` stages verified edits in daemon RAM. Disk stays untouched until
`tx commit` or `tx export`.

## Core workflow

1. Find: `tx find '<regex>' [path...]` prints `path@vN`, then `LINE:TEXT`.
2. Peek: `tx peek <path> <start..end>` or `--block <kind>:<line>`.
3. Edit with `path@vN`, anchors, and `--intent`:
   ```sh
   tx replace path@v1 10..15 --start 'fn run' --end '}' <<'EOF'
   fn run() {}
   EOF
   tx sub 'old_(\w+)' 'new_$1' a.rs b.rs --expect 7
   ```
   Also: `insert`, `delete`, `move`, `batch`.
4. Commit: `tx commit [path...]` (or `tx export --tar out.tar.gz`).

## Rules

- **Trust the `OK` line**: it shows the new range and boundary lines. Do
  not run `tx diff` or `tx peek` to confirm.
- **Line numbers stay valid**: keep the `path@vN` and line numbers you
  have. `tx` rebases them across later edits. Do not peek again. An
  edit conflicts only if it overlaps lines changed after `@vN`. For those
  lines, use the `@vN` and line numbers from the `OK` line.
- **Anchors**: `--start`, `--end`, and `--match` give text that the line
  contains. A missed anchor snaps to the only match within 2 lines
  (`snapped start 3->2`).
- **`sub`**: per-line regex substitution. Use it for renames and in-line
  changes. No match or a wrong `--expect` total rejects all files.
- **`find` text**: trimmed and clipped. Do not copy it as file content.
- **Blocks**: `<kind>:<line>` with kind `indent`, `brace`, `bracket`,
  `paren`, or `para`.
- **Disk**: builds and tests read disk. Run `tx commit` first. Pass paths
  if other agents have staged buffers.
- **Identity**: set `TX_AGENT=<name>` or pass `--agent <name>`.
- **Exit code 2**: the output shows current lines and `@vN`. Retry from
  it.
- **Exit code 4**: the file changed on disk. Run `tx reload <path>`. This
  drops its staged edits. Then edit again.
- **New files**: create an empty file (`: > path`), then run
  `tx insert path@v1 before:1 --raw`.
- **Undo**: `tx undo [tx_id]` reverts a staged transaction.

## On demand

- `tx <subcommand> --help`: flags, examples, `tx batch` JSON format.
- `tx diff [--qf]`, `tx status [--qf]`, `tx open <path>`: inspect or open
  staged changes.
- `.agents/skills/tx/references/hooks.md`: opt-in enforcement hooks.
