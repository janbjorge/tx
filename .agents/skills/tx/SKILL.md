---
name: tx
description: >-
  Edit files through the tx transactional CLI instead of direct disk writes.
  Use when editing files in a tx workspace, running parallel agents,
  supervising edits with tx watch, or exporting patch tarballs.
---

# tx

`tx` stages verified file edits in daemon RAM and leaves disk untouched
until `tx commit` or `tx export`.

## Core workflow

1. Locate targets: `tx find '<regex>' [path...]`
2. Inspect a narrow span or block:
   `tx peek <path> <start..end>` or `tx peek <path> --block <kind>:<line>`
3. Stage edits with version `@vN`, checksums, and `--intent`:
   ```sh
   tx replace path@v1 10..15 --start 'fn run' --end '}' \
     --intent "simplify run" <<'EOF'
   fn run() {}
   EOF
   ```
   Other edit commands: `insert`, `delete`, `move`, `batch`.
4. Review staged changes: `tx diff` or `tx status`.
5. Flush to disk: `tx commit [path...]` (or `tx export --tar out.tar.gz`).

## Rules and gotchas

- **RAM-first**: compilers, linters, and test runners read disk. Run
  `tx commit` before running builds or tests.
- **Commit scope**: pass explicit paths to `tx commit <path...>` if other
  agents have unrelated staged buffers in `tx status`.
- **Verify every edit**: pass `path@vN` from `find`/`peek` and `--start`,
  `--end`, or `--match` text prefixes.
- **Checksums are text, not line numbers**: `--start`, `--end`, and `--match`
  match prefixes of the target lines.
- **Blocks**: `indent:<line>`, `brace:<line>`, `bracket:<line>`,
  `paren:<line>`, `para:<line>`.
- **Multi-agent identity**: set `TX_AGENT=<name>` or pass `--agent <name>`
  and a short `--intent "..."` on every edit.
- **Exit code 2 (conflict/mismatch)**: `tx` prints the current viewport and
  version. Re-read that output and retry with the new `@vN`.
- **Exit code 4 (stale disk)**: an external tool changed the file on disk.
  Inspect with `tx diff`, then run `tx reload <path>` or `tx commit <path>`.
- **New files**: `tx` edits existing files only. Create an empty file first
  (`: > path`), then populate it with `tx insert path@v1 before:1 --raw`.
- **Undo**: run `tx undo [tx_id]` to revert a staged transaction in RAM.

## On-demand references

- Run `tx <subcommand> --help` for full flags, examples, and `tx batch`
  JSON format.
- Read `.agents/skills/tx/references/hooks.md` when configuring opt-in
  enforcement hooks for Claude Code, Cursor, OpenCode, Codex CLI,
  Gemini CLI, or GitHub Copilot.