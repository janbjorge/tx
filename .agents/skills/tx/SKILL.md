---
name: tx
description: >-
  Read, search, and edit existing files in a .tx/ workspace through the tx
  CLI. Use for any change to existing files, including single-line edits,
  version bumps, and documentation updates. A brand-new file can use a
  `create` statement. Do not use for Git commits.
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
Test with `tx run`, then `tx commit` when the checks pass.

## Workflow

1. **Read once.** Run `tx find '<regex>' [path...]` and
   `tx peek <path> <start..end>` in one shell call. Keep `path@vN` and
   line numbers from `tx peek`.
2. **Plan all edits.** Every statement in one `tx exec` sees the
   pre-program snapshot. Two statements cannot edit the same line; merge
   them into one.
3. **Execute once.** Send one `tx exec --intent "<why>" <<'TX'` program
   across all target files.
4. **Test, then commit once.** Run `tx run -- <cmd>` to build or test
   your staged edits. It sees disk plus your staged edits, and other
   agents see none of them. Its writes are lost at exit, and `target/`
   is outside the view. If it fails, fix the staged edits and run it
   again. Run `tx commit [path...]` only after the checks pass, or when a
   tool needs the real disk (git, an editor). Keep the edits staged if
   the user asked to review first. Otherwise do not pause for
   unrequested approval.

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
