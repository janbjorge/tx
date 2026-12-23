# Plan: read flags, whole-file calls and undo per file

Status: approved 2026-12-23. Parts 1, 2 and 3a are built. Open: the live run of
part 2, and the measurement of part 3b.

| Part | State |
| --- | --- |
| 1 | Built. The gate passed: refused calls 30 to 1, right answers 119 to 120 of 120 ([runs](../research/bench/2026-12-23-read-flags/README.md)). |
| 2 | Built. The undo property test covers both calls at 1,000,000 cases. The live run has no cost approval yet. |
| 3a | Built. The property test passed at 1,000,000 cases. It is a separate test, because the actors test has one file. |
| 3b | Not measured. |

## Goal

Close three gaps in tx 0.16.0:

1. Reads: `tx find` refuses the flags that agents type.
2. Files: a program cannot delete or rename a file.
3. Actors: the staged work of one actor blocks the undo and the commit of
   another.

Build a part only if its evidence holds. Each part has a gate and can ship
alone.

## Evidence

Tags: R is measured, I is inferred. The transcripts are the Claude Code
sessions of this repository only, from many tx versions. They include some
deliberate tests. The scripts are not in the repository.

| Part | Measured | Verdict |
| --- | --- | --- |
| Reads | 176 refused `tx find` calls in 48 sessions. 34 of them are from 2026-12-20 or later. **[R]** | Real, small gain for each call |
| Files | 3,054 of 84,653 commits (3.6%) in the 35 corpus repos delete a file or rename it with no change. 2,854 of them also change or add other files. **[R]** | Real: tx cannot stage these commits whole |
| Undo | In a simulation with 4 actors, 70.8% of undos work, against 31.0% today. **[R]** | Works, but agents rarely need it |
| Commit | 56 refusals in 17 episodes. 40 of them are from 4 agents on 2026-12-14. **[R]** | Not proven |

### Reads

- The first refused flag was `-i` 77 times, `-A` 57, `--glob` 19, `-n` 10,
  `-C` 8, `--count` 2, `-l` 2 and `-g` 1. **[R]**
- `-i`, `-A` and `--glob` (`-g`) cover 154 of the 176 (87.5%). A command can
  hold a second flag that tx refuses, so this is an upper limit. **[I]**
- Each refusal costs the agent at least one more call. **[I]**
- `tx peek FILE brace:N` failed 22 times. The help line of `tx peek` shows
  `brace:40` next to `40..90`, so the help causes this error. **[I]**

### Files

- 539 of the 61,171 commits with at most three files (0.9%) delete or rename
  a file. The benefit is mostly in larger refactors. **[R]**
- A rename that also changes the file counts as a delete and an add. **[R]**
- Today the agent runs `rm` or `git mv` on the real disk. `tx run` cannot
  test the deletion before that, and `tx undo` cannot bring the file
  back. **[R]**

### Undo

A prototype ran through `tx run` and was undone. A test staged one-line edits
in 6 files at random, with a chance of 1 in 4 of a bare undo in each step. It
compared every buffer with a model after each step, and all agreed.

| Actors | Undos tried | Work today | Work with the prototype |
| --- | --- | --- | --- |
| 2 | 3,306 | 54.2% | 83.8% |
| 4 | 2,881 | 31.0% | 70.8% |
| 8 | 2,320 | 19.1% | 57.7% |

- "Work today" comes from the rule of today, applied to the same steps. The
  mix of files and undos is invented, so read only the direction. **[I]**
- Two existing tests failed, and both assert the old rule. The other undo
  tests and the property test of two actors passed. **[R]**
- In the 259 transactions of the log of this workspace, 8 had an undo blocked
  at some time by a later edit of another actor. With the new rule: 0. **[R]**
- Most undo refusals in the transcripts are tests of tx. Real demand is
  low. The reason to build this is that the change is small. **[I]**

### Commit

- 7 of the 17 episodes have no later commit in the same transcript. The other
  10 took 54.8 minutes in total, with a median of 1.3 and a maximum of 14.4.
  This time includes other work. **[R]**
- Nobody checked if the edits of one actor compiled without the edits of the
  other. If they do not, a separate commit breaks the build. **[I]**

## Part 1: reads

Design:

- `tx find -i` ignores case.
- `tx find -g GLOB` (`--glob`) keeps the files that match, and `!GLOB` drops
  them. Agents used both forms.
- `tx find -A N` prints N lines after each hit.
- A refused `-C` names `tx find ... | tx peek -`, which prints 3 lines on each
  side. A refused `-n` says that hits have line numbers.
- `tx peek FILE brace:N` works, for all five block kinds. `--block` goes away,
  so there is one way to name a block. This breaks old commands.

This drops `-C`, smart case and the hit count from T3 in `ROADMAP.md`.

Work: `crates/tx-cli/src/main.rs` (flags, `parse_span`),
`crates/tx-domain/src/protocol.rs` (`Request::Find`),
`crates/tx-app/src/find.rs` and `store.rs` (`list_files`).

Risks:

- Context lines must not count toward `--max`.
- `note_read` must get only the lines that the reply shows in full. A cut line
  must not count as read.
- `tx peek -` must read a reply that has context lines.

Gate: 60 search tasks on Haiku 5.5, two runs for each build. Keep the part if
refused reads fall by at least half, and right answers do not fall. The
expected cost is about USD 0.97, at the price of the word tasks.

## Part 2: delete and rename a file

Design, two new calls:

```text
delete_file(
    file="old.rs",
)
rename_file(
    file="old.rs",
    to="new.rs",
)
```

A separate name is safer than `delete(file)` with no `old`. Today that is an
error for a forgotten argument, and it must not start to delete files.

Rules:

- The file must exist, and the target of a rename must not exist.
- The same program cannot edit the file with another call. A later program can
  edit it at the new path.
- `tx undo` brings the file back with its bytes and its mode.
- `tx diff` prints a patch that `git apply` accepts.
- `tx commit` checks the disk hash before it removes a file, as it does before
  a write.
- A commit writes all new files before it removes the old ones. A failure
  between the two leaves an extra file and loses no text.
- The refusal of `.git` and `.claude` paths applies to both calls.

Work, in this order:

1. Spike: show a deleted file as absent in `tx run`. The macOS overlay has
   `remove` (`crates/tx-sandbox/src/overlay.rs:851`). The Linux view stacks
   staged files as a lower layer and needs a whiteout. Nobody tested that with
   bubblewrap. If it fails, stop and decide again. Result: a whiteout in the
   lower layer works on tmpfs and ext4, but the kernel refuses it when the
   temp dir is an overlay, as in a container. An `rm` inside the view works on
   all three, so `tx run` uses that.
2. Domain: a "deleted" state in `Buffer` and in `ViewSpec`. Today a buffer with
   no lines is an empty file, and that must stay different.
3. Store: save the state, with a schema migration.
4. Staging, undo, diff, commit, reload, `find`, `ls` and `peek`.
5. Notation: parser, printer, help and property tests. Update ADR-0011.
6. `tx watch`, the skill and the guides.

Ship delete first. Rename is a delete and a create that keep the mode and the
link between the paths.

Gate: 30 corpus commits that delete or rename a file, with Haiku on both
builds. The old build can use `rm` and `git mv`. The part passes if:

- the new build has at least as many right results, and
- every accepted program undoes to the exact old tree, and
- the first try on the standard sample does not fall. Two more calls make the
  help longer, and that can hurt the other calls.

`bench/corpus.py` drops these commits today, so it needs a new selection.

## Part 3: actors

### 3a: undo per file

Design:

- A bare `tx undo` takes the latest staged transaction of this actor.
- `tx undo ID` takes any staged transaction.
- tx refuses if a later staged transaction edits one of the same files. The
  error names that transaction and its actor.

Work: `undo` in `crates/tx-app/src/workspace.rs:447`. The prototype changes
only this function. Keep the simulation as a test. Change the two tests that
assert the old rule, and extend the actors property test to several files:
it has one file today, so it cannot see the new rule.

Gate: the property tests pass at 1,000,000 cases (`just fuzz-deep`).

### 3b: commit only your own edits

Do not build this yet. It changes ADR-0003 and ADR-0005, because one buffer
then holds text that is on disk and text that is not.

First run 2 and 4 agents on tasks that share files (T20 in `ROADMAP.md`), and
count two things for each refused commit:

- Do the edits of the two actors touch separate lines?
- Do the edits of the one actor pass the tests alone?

Build it only if both are true for at least half of the refused commits.

## Order

1. Part 3a. It is the smallest, and the prototype works.
2. Part 1, then its live run.
3. Part 2, from the spike.
4. The measurement for part 3b.

Each part is one release, with its documents in the same commits.

## Decisions for the owner

The owner took all three recommendations on 2026-12-23. D-c covers part 1
only.

- D-a. Remove `--block` from `tx peek`, or keep both forms? Recommended:
  remove it.
- D-b. `delete_file` and `rename_file` as names? Recommended: yes.
- D-c. Pay for the live runs? Part 1 is about USD 0.97. Part 2 has no
  estimate, because no earlier run has tasks of this kind.
