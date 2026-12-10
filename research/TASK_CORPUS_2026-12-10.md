# Task corpus for the notation trial

Status: draft, 2026-12-10. The trial did not run. The owner adopted the
notation on 2026-12-10 without it (ADR-0011).
The tasks marked New have no fixture.
This note records evidence and makes no decision.

The counts are **[R]**: they come from the `tx` log and the git history
of this workspace. The expected result is **[I]**.

## Evidence

The `tx` log of this workspace holds 327 transactions from agents.
309 are committed. Their diffs contain 1,259 change runs.
A change run is one group of removed and added lines.

| Shape of a change run | Runs | Share |
| --- | ---: | ---: |
| Replace lines | 665 | 53% |
| Insert lines | 308 | 24% |
| Change inside lines, same line count | 189 | 15% |
| Delete lines | 97 | 8% |

| Property of a transaction | Transactions | Share |
| --- | ---: | ---: |
| More than one change run | 108 | 35% |
| More than one file | 9 | 3% |
| Same change inside lines 3 or more times (rename) | 6 | 2% |
| Removed text appears again as added text (move) | 2 | 1% |
| Same inserted lines 2 or more times (repeated insert) | 1 | 0.3% |

- The median run adds 2 lines and removes 1. The 90th percentile adds 9.
- 64% of the runs are in Markdown, 26% in Rust, 4% in Python.
- Git shows 101 file additions in 32 commits, 1 deletion, and no rename.
- In the `tx` crates, 27 of 859 functions (3%) have a definition line
  that occurs two or more times in the same file.

Limits of this evidence:

- It is one workspace, and most of the work is documentation.
- Agents made these edits with today's commands. The commands shape the
  edits. One `replace` can give several change runs.
- New files do not go through `tx` today, so the log does not show them.
- The analysis ran in a shell session. The repository does not contain it.

## What the evidence says

Most edits are small changes to one file after a read.
A read is necessary for them with each tool, so the best result is a tie.
The edits that a program can do without a read are rare here: 3% of the
transactions are a rename or a move.

The measured benchmark has three tasks. Two of them are from that 3%.
A corpus with equal weights makes the notation look better than it is.
A total must use these shares as weights.

## Tasks

"Route in v0" tells how a v0 program does the task.

| Id | Task | Shape | Route in v0 | Fixture |
| --- | --- | --- | --- | --- |
| 1 | Correct three statements in one function | Replace lines | After a read | `single_fn_edit` |
| 2 | Add a function after an existing function | Insert lines | After a read | New |
| 3 | Change one value in a configuration file | Change inside a line | Without a read | New |
| 4 | Remove an unused function | Delete lines | Without a read | New |
| 5 | Make four separate changes in one file | Several runs | After one read | New |
| 6 | Rewrite a paragraph and a table row in Markdown | Replace lines | After a read | New |
| 7 | Rename a function in three files | Rename | After a search | `multi_file_rename` |
| 8 | Move a function to a different file | Move | Without a read | `block_move` |
| 9 | Insert text with `$`, `\`, quotes, braces, and `\|` | Insert lines | After a read | New |
| 10 | Change a method whose definition line occurs twice | Replace lines | After a read | New |
| 11 | Move a function that has a decorator | Move | After a read | New |
| 12 | Add a new file and import it | New file | Not possible | New |
| 13 | Two agents change different parts of one file | Concurrent | After a read | New |

Why each group is there:

- Tasks 1 to 6 are the common shapes. The notation must not cost more
  than native editing on them.
- Tasks 7 and 8 are the rare shapes where a program can save a turn.
- Task 9 tests raw text against shell and JSON escapes.
- Tasks 10, 11, and 12 each test one item that v0 leaves out: a target
  inside a block, a block with the lines above it, and a new file.
  A failure or an added turn there is the proof of need.
- Task 13 tests a guarantee that native editing does not give.

Not in the corpus: a repeated insert or delete. The log has one in 309
transactions. `each` gets a task if a different workspace shows more.

## Expected result

This is a prediction. No measurement replaced it.

- Tasks 1, 2, 5, 6, 9, 10, and 11 need a read with each tool. The
  notation is about 20 tokens longer, so it ties or loses by a few
  percent.
- Task 7 needs a count in v0, so it needs a search first. A native `sed`
  does it in one turn with no check.
- Tasks 3, 4, and 8 can save one turn.
- Task 12 fails in v0. Task 13 can fail with native editing.

If the prediction holds, the notation does not pass a cost gate of 20%
on the weighted total. The case for `tx` then rests on its guarantees:
staged review, atomic programs, and safe concurrent edits.
