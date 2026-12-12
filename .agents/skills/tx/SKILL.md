---
name: tx
description: >-
  Read, search, and batch-edit existing files through the tx transactional
  CLI in a .tx/ workspace, with parallel agents, or under tx watch.
  Do not use for creating brand-new files from scratch or for Git commits.
---

# Edit files transactionally with tx

`tx` is a RAM-first transactional file editor rooted at `.tx/`. Disk files
stay unchanged until `tx commit` writes them. One `tx exec` program stages
edits atomically across files, and one `tx undo` reverts the whole program.

## Batch workflow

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

## Workspace rules

- Read and search workspace files with `tx find` and `tx peek`. Edit
  existing files only with `tx exec`.
- Never bypass `tx` when a program fails. Read the error output, fix the
  program, and run `tx exec` again.
- For parallel agents, share one `.tx/` root and set `TX_AGENT=<name>` on
  each command. Never use `git worktree`.

## Learning the CLI

- `tx --help`: commands and workflow overview.
- `tx exec --help`: full edit notation, verbs, targets, layout rules, and
  examples.
- `tx <command> --help`: flags for any command.

## References

- [Recovery and multi-agent](references/recovery.md): conflicts, exit
  codes, `tx reload`, `tx undo`, new files, and `TX_AGENT`.
- [Host enforcement hooks](references/hooks.md): optional hook setup.
