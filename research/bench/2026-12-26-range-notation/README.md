# How models write the lines of a file

Counts of 2026-12-26 with `count.py`, over the public sessions of the
[tool-token study](../2026-12-26-tool-tokens/README.md). The question: which
notation for several ranges of several files do models know already?
Evidence tags: R (measured), I (inferred).

The script reads 32,546 sessions. 59 agent configurations have 100 or more
of them. It counts only text that a model wrote, and leaves out tool output.
"Configs" counts the configurations with at least one use.

| Where | Notation | Uses | Sessions | Configs |
| --- | --- | --- | --- | --- |
| Prose | `a.rs:40` | 12,482 | 2,129 | 51 |
| Prose | `a.rs:40-80` | 1,640 | 411 | 43 |
| Prose | `a.rs:40,80` | 403 | 181 | 15 |
| Prose | `a.rs:40-80,90-99` | 59 | 29 | 12 |
| Prose | `a.rs 40-80` | 164 | 78 | 11 |
| Prose | `a.rs#L40-L80` | 17 | 13 | 8 |
| Prose | `a.rs 40..80`, the old form of `tx peek` | 1 | 1 | 1 |
| Prose | `a.rs:40..80` | 0 | 0 | 0 |
| Prose | `lines 40-80` | 33,435 | 8,132 | 57 |
| Prose | `lines 40..80` | 166 | 54 | 7 |
| Call | `sed -n 40,80p` | 540,792 | 24,860 | 59 |
| Call | `sed -n '1,9p;40,80p'` | 1,982 | 812 | 37 |
| Call | `a.rs:40-80` | 748 | 77 | 24 |

- A path, a colon and a line is the form that models use to name a place. The
  sign between two lines is `-`. **[R]**
- The comma after a colon separates places. All 403 uses of `a.rs:40,80` go
  up, and the 14 that I read are lists, not ranges. **[R]**
- `sed` leads in calls, but its comma is a range. Models join two `sed` ranges
  in one program in few sessions. **[R]**
- So `a.rs:1-9,40-80 b.rs:5-30` needs the least teaching. **[I]**

Limits:

- Prose shows what models read and write, not what they type at a new tool.
  No model run tested `tx peek` with this form.
- The patterns need a file extension from a list, and count `L40` forms and
  text that a model copied from an issue too.

`results.json` has every notation and the share for each configuration.
