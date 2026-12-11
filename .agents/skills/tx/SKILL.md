---
name: tx
description: >-
  Read, search, and batch-edit existing files through the tx transactional
  CLI in a .tx/ workspace, with parallel agents, or under tx watch.
  Do not use for creating brand-new files from scratch or for Git commits.
---

# Edit files transactionally with tx

`tx` stages edits in `.tx/` at the workspace root. Disk files stay
unchanged until `tx commit` writes them. One `tx exec` program stages
all edits atomically across files, and one `tx undo` reverts the whole
program.

## Batch workflow

1. **Read once.** Combine `tx find '<regex>' [path...]` and
   `tx peek <path> <start..end>` in one shell call. Search output is
   clipped; keep `path@vN` and line numbers from `tx peek`.
2. **Plan all edits.** Every statement in one `tx exec` sees the
   pre-program snapshot. Line numbers from the same read do not shift
   across statements. Two statements cannot edit the same line; merge
   them into one.
3. **Execute once.** Send one `tx exec --intent "<why>" <<'TX'` program
   for all planned edits across all files. Do not split into one program
   per edit unless a later edit depends on command output.
4. **Commit once.** Run `tx commit [path...]` before builds or tests,
   because builds read disk. Keep edits staged only when the user asks to
   review before disk writes. Do not add an unrequested approval step.

```sh
tx find 'parse_kv_pairs' src/
tx peek src/pricing.py 140..160
```

## Notation at a glance

| Verb | Required fields (in exact order) |
| --- | --- |
| `replace` | `file`, TARGET, `with` |
| `delete` | `file`, TARGET |
| `insert` | `file`, PLACE, `with` |
| `move` | `file`, TARGET, `to { file, PLACE }` |
| `sub` | `file`, `target { all lines }` or TARGET, `find`, `with`, `expect` |

| Form | Fields | Notes |
| --- | --- | --- |
| `target { line }` | `where` | Single line containing literal text |
| `target { block KIND }` | `where` | `KIND`: `indent`, `brace`, `bracket`, `paren`, `para` |
| `target { lines N..N }` | `first`, `last` | Needs `PATH@vN` in `file` |
| `target { region }` | `from`, `until` | From `from` line down to before `until` |
| `target { all lines }` | none | `sub` only; `file` accepts multiple paths |
| `place { before\|after TARGET }` | target fields | Or `before first line`, `after last line` |

Batched `move` and `sub` across files (no read needed):

```text
tx exec --intent "move parse_kv_pairs" <<'TX'
move {
  file { pipeline.py }
  target { block indent }
  where { def parse_kv_pairs( }
  to {
    file { parsers.py }
    place { after last line }
  }
}

sub {
  file { pipeline.py }
  target { all lines }
  find { ^(from parsers import .*)$ }
  with { $1, parse_kv_pairs }
  expect { 1 }
}
TX
```

Numbered-span `replace` with a multi-line `with` block:

```text
tx exec --intent "round discounted total" <<'TX'
replace {
  file { pricing.py@v1 }
  target { lines 147..149 }
  first { taxed = }
  last { return discounted }
  with {
    total = round(discounted, 2)
    return total
  }
}
TX
```

## Six rules that prevent rejects

1. **One-line vs block values.** Write raw text inside `NAME { value }`,
   with no quotes and no escapes. Use one-line form for normal single
   lines, balanced `{}` included. You must use a block when a value is
   empty, multi-line, ends with a space, tab, or ` }`, starts with
   `field {`, or has **unmatched `{` or `}`** (such as `}` or
   `fn foo() {`). Using a block for a normal single line is an error.
2. **Block indentation.** Place `NAME {` and closing `}` at 2 spaces.
   Indent value lines by 4 or more spaces. `tx` strips 4 layout spaces
   and keeps the rest verbatim.
3. **`@vN` versions.** `PATH@vN` is required only on `target { lines N..N }`,
   which always requires `first` and `last`. Do not put `@vN` on `where`,
   `region`, or `all lines`.
4. **Uniqueness and counts.** `where` is literal, case-sensitive, and
   must match exactly 1 line. `sub` always needs `expect { N }` with
   `N > 0`.
5. **Strict layout.** Use lowercase keywords, exact field order, 1 empty
   line between statements, and a quoted heredoc `<<'TX'`.
6. **On reject.** Nothing stages. Read the compiler-style `help:` block,
   fix all reported lines, and resend. A layout error prints the
   corrected program. Do not re-read files first, and do not bypass `tx`.
   Run `tx exec --help` for live syntax.

## References

- [Notation and examples](references/notation.md): verb templates,
  multi-file `file`, `sub` regexes, indentation, and common rejects.
- [Recovery and multi-agent](references/recovery.md): conflicts,
  exit codes, `tx reload`, `tx undo`, new files, and `TX_AGENT`.
- [Host enforcement hooks](references/hooks.md): optional hook setup.

Use `tx status`, `tx diff`, `tx open <path>`, and `tx <command> --help`
for live workspace inspection and flags.
