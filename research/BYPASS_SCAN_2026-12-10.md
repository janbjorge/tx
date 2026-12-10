# Edits that agents made outside tx

Status: 2026-12-10. This note records evidence and makes no decision.

## Method

- The source is the Claude Code transcripts of one developer machine,
  for all projects. **[R]**
- A script read 218,960 tool calls. It kept each shell or script call
  that reads a file and writes it back: 5,623 scripts. **[R]**
- Regular expressions sorted each script into shapes. A script can have
  more than one shape. **[R]**
- The scan script and the transcripts are not in the repository. The
  transcripts are private, so this note names no project.

## Counts

| Shape of the script | Scripts |
| --- | ---: |
| Plain text replacement (`str.replace`) only | 4,178 |
| Text between two located lines: `s.index(A)`, `s.index(B)`, then a slice | 408 |
| Lines removed by a test in a list comprehension | 101 |
| The same edit in a loop over files | 61 |
| Indentation change (`textwrap`, a prefix on each line) | 17 |
| A regular expression across lines (`A.*?B` with `re.S`) | 11 |
| A regular expression for each line (`re.M`) | 11 |
| A replacement inside a slice between two located lines | 10 |
| Sorted lines | 8 |

All counts are **[R]**. One project has 373 of the 408 slice scripts.

## Checks

- A hand check of 15 random slice scripts found 15 region edits. Each
  deletes or replaces the text from one located line up to a second
  located line. **[R]**
- In 13 of the 15, the second located line is not part of the cut:
  `s[:i] + s[j:]`. **[R]**
- Several of the 15 search the second line after the first:
  `s.index(B, i)`. **[R]**
- The samples of the list comprehension, indentation, and sort shapes
  are mostly analysis code, not edits. **[R]**

## What the evidence says

- A region between two located lines is the one missing operation with
  a clear count. **[I]**
- Plain replacements are possible with `tx` today. They show habit,
  not a missing operation. **[I]**
- An operation for each located line, a copy, and an indentation
  change have no clear count here. **[I]**

## Limits

- One machine and one developer. One project gives most of the region
  hits.
- Regular expressions miss shapes and give false hits. Only the region
  shape had a hand check.
- The scan sees scripts, not intent. A script can do a region edit in a
  shape that the expressions do not find.
