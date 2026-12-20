---
name: tx
description: >-
  Read, search, and edit existing files in a .tx/ workspace through the tx
  CLI. Use for any change to existing files, including single-line edits,
  version bumps, and documentation updates. Do not use for brand-new files
  or for Git commits.
---

# Edit files transactionally with tx

`tx` is a RAM-first transactional file editor rooted at `.tx/`. Disk files
stay unchanged until `tx commit` writes them. One `tx exec` program stages
edits atomically across files, and one `tx undo` reverts the whole program.

## Quick start

Two common edits:

```sh
tx exec --intent 'rename timeout' <<'TX'
replace
  file
    | config.py
  target
    | line
  where
    | timeout = 30
  with
    | timeout = 60
end
TX

tx exec --intent 'add import' <<'TX'
insert
  file
    | app.py
  place
    | after line
  where
    | import os
  with
    | import sys
end
TX
```

Layout: a verb line, then each field name alone on a line, then its text
on lines that start with `| `. A lone `|` is an empty line. Text is exact.
`end` closes the program. A `move` is file, TARGET, `to`, PLACE.
Run `tx commit` when the edits stage.

## Workflow

1. **Read once.** Run `tx find '<regex>' [path...]` and
   `tx peek <path> <start..end>` in one shell call. Keep `path@vN` and
   line numbers from `tx peek`.
2. **Plan all edits.** Every statement in one `tx exec` sees the
   pre-program snapshot. Two statements cannot edit the same line; merge
   them into one.
3. **Execute once.** Send one `tx exec --intent "<why>" <<'TX'` program
   across all target files.
4. **Commit once.** Run `tx commit [path...]` before builds or tests,
   because builds read disk. Do not pause for unrequested approval.
   To build or test staged edits without writing them, run
   `tx run -- <cmd>`. The command sees disk plus your staged edits.
   Its writes are lost at exit, and `target/` is outside the view.

## Workspace rules

- Read and search workspace files with `tx find` and `tx peek`. Edit
  existing files only with `tx exec`.
- Never bypass `tx` when a program fails. Read the error output, fix the
  program, and run `tx exec` again.
- For parallel agents, share one `.tx/` root and set `TX_AGENT=<name>` on
  each command. Never use `git worktree`.
- `tx exec` cannot delete or rename a whole file. Commit first, then use
  `git rm` or `git mv`. Run `tx reload <path>` if `tx commit` says
  `STALE`.
- Before you edit a file that others touch, run `tx log <path>` to see
  who changed it and why.

## Learning the CLI

- `tx --help`: commands and workflow overview.
- `tx exec --help`: full notation. Read it for a verb or target not shown
  above, or when `tx exec` rejects a program.
- `tx <command> --help`: flags for any command.

## References

- [Recovery and multi-agent](references/recovery.md): conflicts, exit
  codes, `tx reload`, `tx undo`, new files, and `TX_AGENT`.
- [Host enforcement hooks](references/hooks.md): optional hook setup.
