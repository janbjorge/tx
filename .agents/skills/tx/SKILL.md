---
name: tx
description: >-
  Read, search, and edit existing files in a .tx/ workspace through the tx
  CLI. Use for any change to existing files, including single-line edits,
  version bumps, and documentation updates. A brand-new file can use a
  `create` call. Do not use for Git commits.
---

# Edit files transactionally with tx

`tx` is a RAM-first transactional file editor rooted at `.tx/`. Disk files
stay unchanged until `tx commit` writes them. One `tx exec` program stages
edits atomically across files, and one `tx undo` reverts the whole program.

## Quick start

```sh
tx exec --intent 'raise timeout' <<'TX'
replace(
    file="config.py",
    old=r"""
timeout = 30
""",
    new=r"""
timeout = 60
""",
)
TX
```

The calls are `replace`, `delete`, `insert`, `move`, `create`,
`delete_file`, and `rename_file`.
`replace(file, find, new)` replaces each match of a regular expression.
For several files, write `files=["a.py", "b.py"]` in place of `file`.
Read `tx exec --help` before your first edit. Run `tx help <call>` for
more about one call, or after a refusal. `tx --help` lists the commands,
and `tx <command> --help` lists the flags of one.

- Start the code on the line after `r"""`.
- Write the closing `""",` at column 1.
- Copy whole old lines exactly, with their indent.
- If the lines are in several places, add the lines above or below to
  `old` of a `replace`, and write them in `new` too. In `delete`, an
  added line is deleted as well, so use `replace` there.
- `move` and `delete` take a blank line along only if you quote it.

## Workflow

1. **Read once.** Run `tx find '<regex>' [path...]`. Then read all the
   lines that you need in one call:
   `tx peek a.rs:1-40,90-120 b.rs:5-30`. `b.rs:brace:90` reads the block
   at line 90. `tx find` takes `-i`, `-g GLOB` and `-A N`.
2. **Plan all edits.** Every call in one `tx exec` sees the files as they
   were before the program. Two calls cannot edit the same line; merge them
   into one.
3. **Execute once.** Send one `tx exec --intent "<why>" <<'TX'` program
   across all files.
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
- Delete or rename a whole file with `delete_file(file)` or
  `rename_file(file, to)`, not with `rm` or `mv`. Edit a renamed file in a
  second program. Run `tx reload <path>` if `tx commit` says `STALE`.
- Name many targets in one call, not one in each: `tx diff a.rs src/`,
  `tx commit a.rs src/`, `tx undo 7 6`. A directory means the files below it.
- Before you edit a file that others touch, run `tx log <path>` to see
  who changed it and why.

## References

- [Recovery and multi-agent](references/recovery.md): conflicts, exit
  codes, `tx reload`, `tx undo`, new files, and `TX_AGENT`.
- [Host enforcement hooks](references/hooks.md): optional hook setup.
