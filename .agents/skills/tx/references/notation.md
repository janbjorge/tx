# `tx exec` notation reference

Feed a program to `tx exec --intent "<why>" <<'TX'` on stdin.
Quote the heredoc delimiter (`<<'TX'`) so the shell keeps `$` and `\` raw.

## Program structure and layout

Separate statements with one empty line.
All statements stage as one transaction, or none do.
Every statement reads the pre-program file snapshot.
Line numbers from one read stay valid across all statements in a program.

Write lowercase keywords separated by one space.
Keep fields in the exact order shown in each verb template.
Indent statement fields by 2 spaces and close the statement with `}` at
column 0.

Fields use two forms. Values are raw text with no quotes and no escapes.

1. One-line form: `NAME { value }`.
   `tx` reads the text between `NAME { ` and the last ` }` on that line.
   Use this form for any single line of text, including balanced braces.
2. Multi-line block:
   ```text
     NAME {
       line one
       line two
     }
   ```
   Use a block for multi-line text, or for a single line that:
   - is empty,
   - starts with a field name followed by ` {`,
   - ends with a space or a tab,
   - ends with ` }`, or
   - has an unequal count of `{` and `}`.

Warning: putting a normal one-line value in a multi-line block is an error.

In a multi-line block, `tx` strips `indent(NAME) + 2` spaces from each
value line: 4 spaces for statement fields, 6 spaces inside `to { ... }`.
Extra leading spaces stay as content.
Braces inside a block are literal text.
Only a `}` at `indent(NAME)` ends the block.

## Verb templates

```text
replace {
  file { PATH }
  TARGET
  with { TEXT }
}

delete {
  file { PATH }
  TARGET
}

insert {
  file { PATH }
  PLACE
  with { TEXT }
}

move {
  file { PATH }
  TARGET
  to {
    file { PATH }
    PLACE
  }
}

sub {
  file { PATH }
  SCOPE
  find { PATTERN }
  with { TEXT }
  expect { N }
}
```

Use a `file` block to run one statement across several files (one path per
line).
Each file must match once, or the program fails.
`move` accepts only one source file.

```text
sub {
  file {
    src/alpha.rs
    src/beta.rs
  }
  target { all lines }
  find { old_name }
  with { new_name }
  expect { 4 }
}
```

## Targets, places, and scopes

`where`, `first`, `last`, `from`, and `until` are literal and
case-sensitive.
Each must locate one unique line.

| Form | Fields | Meaning |
| --- | --- | --- |
| `line` | `target { line }` + `where { TEXT }` | Single line containing `TEXT`. |
| `block KIND` | `target { block KIND }` + `where { TEXT }` | Block starting at the `where` line. `KIND`: `indent`, `brace`, `bracket`, `paren`, `para`. Decorators and comments above the `where` line stay outside the block. |
| `lines N..N` | `target { lines N..N }` + `first { TEXT }` + `last { TEXT }` | Line span from a read. Requires `PATH@vN` in `file`; `@vN` is invalid on other targets. |
| `region` | `target { region }` + `from { FROM }` + `until { UNTIL }` | Lines from `FROM` down to the line before `UNTIL`. The `UNTIL` line is excluded. |

`PLACE` is one of:

- `place { before TARGET }` or `place { after TARGET }`, followed by that
  target's fields (for example `place { before line }` then `where { TEXT }`).
- `place { before first line }` or `place { after last line }` (no `where`).

`SCOPE` in `sub` is either `target { all lines }` or any single-file
`TARGET`.

## Indentation alignment

- `replace`: aligns `with` lines to the indent of the first target line.
- `insert` before or after a target: adds the first target line's indent
  only when the first non-empty new line has zero indent.
  When the first non-empty line already has spaces, `tx` inserts all lines
  as written.
- `move` and `sub`: no automatic indentation.

## Regex and capture groups in `sub`

- `find` runs a line-by-line regular expression.
  Escape `. ( ) [ ] { } * + ? ^ $ | \` with `\` to match literal text.
- `with` must be strictly one line.
  Use `$1` or `${name}` for capture groups, and `$$` for a literal `$`.
  Write `${1}_x`, not `$1_x`; referencing a missing group is an error.
- `expect { N }` is required with `N > 0`.
  `N` is the exact total match count across all files in the statement.

## Common rejects: wrong vs right

| Problem | Wrong | Right |
| --- | --- | --- |
| Unmatched brace in one-line field | `last { } }` | Multi-line block: `last {` / `    }` / `  }` |
| Normal one-line value in a block | `with {` / `    return x;` / `  }` | `with { return x; }` |
| Missing `@vN` on `lines N..N` | `file { app.rs }` with `target { lines 1..4 }` | `file { app.rs@v1 }` with `target { lines 1..4 }` |
| Extra `@vN` on `where` target | `file { app.rs@v1 }` with `target { line }` | `file { app.rs }` with `target { line }` |
| Under-indented block line | `with {` / `  let x = 1;` / `  }` | `with {` / `    let x = 1;` / `  }` (4+ spaces) |
| Trailing space in one-line field | `where { foo  }` | Multi-line block: `where {` / `    foo ` / `  }` |
| `expect { 0 }` or wrong count | `expect { 0 }` | `expect { 2 }` (exact positive match count) |

Exit codes: `0` staged, `2` selection or check failed, `3` bad program,
`4` stale file.
Layout errors return the corrected program on stderr.
