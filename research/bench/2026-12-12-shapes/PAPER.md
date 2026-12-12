# Paper check of scope, each and copy

Date: 2026-12-12. This is task 0c of the scope, each and copy plan.
Build: tx 0.4.0 at ea1750f.

## Result

No concept passes gate 1 of decision D-d: "Task 0c shows fewer
statements, or no versioned span, on most of its tasks."

| concept | tasks | the form fits | fewer statements or no span | needed for most | fewer spans |
|---|---|---|---|---|---|
| scope | 20 | 10 | 5 | 11 | 9 |
| each | 6 | 2 | 2 | 4 | 2 |
| copy | 8 | 1 | 0 | 5 | 0 |

Decision D-c says: build C1 or C2 only if it beats typing the block again
on most of the 8 copy tasks, with no extra round trip. C1 fits 1 task and
adds a statement there. C2 fits no task. The data points to C3: no copy.

## Method

- Three Sonnet agents took 9 tasks each. For each task, an agent wrote the
  shortest correct program in today's notation (`today.txn`). It ran the
  program on a scratch copy of `before/` and compared the result with
  `after/`.
- Then the agent wrote the program in each proposed form that fits the
  task: `scope.txn`, `each.txn`, `copy-c1.txn` or `copy-c2.txn`. The
  proposed forms do not parse yet, so nobody ran them.
- Shortest means the fewest statements, then the fewest spans, then the
  fewest `with` lines.
- The main session ran all 27 `today.txn` programs again with `verify.py`
  on a clean build of ea1750f. 27 of 27 give `after/` exactly.
- 3 tasks also add a file, and tx cannot create files yet. The check skips
  these files: `.github/pr-submit.yml` (fastapi-5cd0678fb6), `.github/pr-push.yml` (fastapi-b5e1562a1e), `src/middleware/etag/digest.test.ts` (hono-7195c24860).
- `verify.py` counts each program. Statements are verb heads, `with` lines
  are the lines of `with` values, and spans are `lines N..N` targets. Each
  cell below is statements/`with` lines/spans.
- A task passes gate 1 when the proposed program has fewer statements,
  or when it has no span and today's program has one.
- `results-g1.jsonl` to `results-g3.jsonl` keep the notes of the agents,
  with the reason for each result.

## Scope (20 tasks)

| task | today | scope | result |
|---|---|---|---|
| bubbletea-18d6fa3b34 | 6/38/2 | 6/38/1 | fewer spans |
| bubbletea-f3d74b724c | 2/3/2 | 2/3/1 | fewer spans |
| fastapi-23e4a10434 | 10/27/1 | - | no fit |
| fastapi-8069eadf5e | 5/2/3 | 5/2/0 | pass: no span |
| fastapi-b5e1562a1e | 7/28/0 | 7/26/0 | no gain |
| fastapi-f75181e4ad | 6/35/1 | - | no fit |
| ghostty-5bc6588e43 | 5/30/0 | - | no fit |
| gleam-e469c46428 | 3/3/0 | - | no fit |
| hono-241ae4c72b | 4/18/0 | - | no fit |
| hono-7195c24860 | 7/26/1 | 7/26/0 | pass: no span |
| hono-f6aa913c3f | 7/29/0 | - | no fit |
| ohmyzsh-076d692dac | 6/6/1 | - | no fit |
| okhttp-4e884abb1a | 5/14/2 | 5/14/1 | fewer spans |
| okhttp-6846f1f679 | 5/7/0 | - | no fit |
| phoenix-091fcb05bc | 6/12/0 | - | no fit |
| pydantic-d0ffa0951e | 10/33/2 | 10/33/0 | pass: no span |
| tinygrad-22ffff3258 | 8/27/6 | 12/24/1 | fewer spans, more statements |
| tinygrad-3cb786f447 | 2/14/0 | - | no fit |
| tmux-3f5478af5e | 2/2/1 | 2/2/0 | pass: no span |
| tmux-6967f54774 | 2/13/1 | 2/13/0 | pass: no span |

The reasons of the agents for each task that does not pass:

- bubbletea-18d6fa3b34: "// Initialize context and teardown channel." occurs twice in tea.go (NewProgram and Run), so the insert needed a versioned span; inside the Run brace block it is unique. The 665..668 replace stays a span (a multi-line replace, not one located line).
- bubbletea-f3d74b724c: p.cancel() occurs 3 times in tea.go; inside the recoverFromGoPanic brace block it is unique, so the span for it goes away. The comment replace is outside the block and keeps its span.
- fastapi-23e4a10434: No span in today program. Every unique line is located by where; the one repeated line ("        flat_dependant," in routing.py) is handled by an anchored sub, and sub already takes a scoped target. The multi-line joins are block paren targets with unique heads. The only repeated-text line sits in a tuple whose head "(" is not unique, so within would fail.
- fastapi-b5e1562a1e: "timeout-minutes: 5" occurs in both jobs. Inside the unique "pre-commit:" job block one where locates it, so the permissions insert needs 3 with-lines instead of a 5-line region replace (or one versioned span). Weak gain: statements stay equal. Not used for the commit-step "if: env.HAS_SECRETS == 'true'" (2 lines identical in 2 steps whose heads are not unique, and a scoped replace plus a separate insert would add a statement over the region replace).
- fastapi-f75181e4ad: Every where in the program is unique; the only repeated lines are the xfail decorators (top-level, no enclosing block, so there is no within head) and lines inside the two tests that are replaced as a whole. One span replace of 25..47 gives 1 statement; scoping each repeated line (status_code == 200, "pragma: no cover" json head, items) would need 3 scoped replaces plus the decorator span, so scope makes it longer. A region replace without a span exists but must retype get_client (+6 with-lines).
- ghostty-5bc6588e43: every where text is already unique in its file (e.g. "const slices = slices:", "var node_ = fingerprint.nodes[0].prev;"); no place needs a block to be located
- gleam-e469c46428: only sub statements over all lines; sub already takes any scope and no block is needed
- hono-241ae4c72b: every where is unique in its file (describe(...) and it(...) heads, signatureStartPos < 1); sub covers the 3 INVALID lines
- hono-f6aa913c3f: every where is unique (expect(res.status).toBe(404) occurs once in the file, as does each comment and `const res = c.res as Response`)
- ohmyzsh-076d692dac: the only non-unique where is the top-level _per_directory_history_directory= line (it also occurs inside a function); it sits in no block with a unique head (its paragraph is the line itself), so within cannot locate it and a span is still needed; all other wheres are unique
- okhttp-4e884abb1a: executeHttpExchange() occurs in several tests, so the client= block needs a versioned span (315..315); within the fun head plus where locates it. The KDoc goes before @Test, which is outside the fun block, so that span stays
- okhttp-6846f1f679: every where is unique; the one awkward part (rename every includeHttps except the default line) is a sub-regex problem that a block scope does not fix
- phoenix-091fcb05bc: every line the edits locate is unique in its file or is reached by a sub with expect 3, a region or a block indent; no span and no repeated text, so there is nothing for within to disambiguate
- tinygrad-22ffff3258: the file holds two near-identical training functions, so most texts repeat; def train_gptoss(): scopes single lines (E1, def step, 3 lines near optim_step, dev-time sub, 2 wandb deletes) and removes 5 of 6 spans, but every 2-line span becomes 2 statements (12 vs 8); the 24-line rewrite stays a span; unrunnable
- tinygrad-3cb786f447: the insert anchor (def test_template_starts_reasoning) is unique and the 4 mock_call edits are one sub with expect 4; no line needs a block to locate it

## Each (6 tasks)

| task | today | each | result |
|---|---|---|---|
| docker-python-6c812a5b75 | 5/8/0 | - | no fit |
| fastapi-5cd0678fb6 | 8/12/0 | - | no fit |
| fastapi-8069eadf5e | 5/2/3 | 3/2/0 | pass: fewer statements, no span |
| pydantic-d0ffa0951e | 10/33/2 | 9/24/0 | pass: fewer statements, no span |
| tmux-377a810168 | 4/4/3 | - | no fit |
| tmux-fd82e25383 | 6/26/2 | - | no fit |

The reasons of the agents for each task that does not pass:

- docker-python-6c812a5b75: Today one delete with a region and a two-path file field removes the 3 lines (comment, ENV, blank) from both Dockerfiles. each deletes only lines that contain TEXT: it needs 2 statements (pull/557 and ENV PYTHONIOENCODING) and cannot remove the blank line (no TEXT locates it), so the result would not match after/. The template edits are 4 unique inserts; each has no place of equal shape.
- fastapi-5cd0678fb6: The file field already runs a statement once per path, and in each file the line to delete (token: ...secrets.FASTAPI_LATEST_CHANGES) is unique, so the delete is 1 statement for both files today. Every repeated text per file (github-actions[bot], persist-credentials: true) is a sub, which already counts matches with expect. each would only add an expect to the same delete; nothing shrinks.
- tmux-377a810168: the where text locates 4 lines (190, 260, 362, 401), only 3 get the insert; the one at line 260 sits in a nested if and must stay unchanged, so no shared text finds exactly the 3 places
- tmux-fd82e25383: only the two rlower = grid_view_y(gd, rlower); lines are deleted but the text occurs on 5 lines of the file; no other change repeats a text over all places, each edit differs

## Copy (8 tasks)

| task | today | C1 or C2 | result |
|---|---|---|---|
| bubbletea-18d6fa3b34 | 6/38/2 | - | no fit |
| ghostty-241a7bca3b | 2/35/0 | - | no fit |
| hono-241ae4c72b | 4/18/0 | - | no fit |
| hono-720b566290 | 3/32/0 | - | no fit |
| hono-f6aa913c3f | 7/29/0 | - | no fit |
| ohmyzsh-076d692dac | 6/6/1 | - | no fit |
| okhttp-4e884abb1a | 5/14/2 | - | no fit |
| phoenix-bbbf31dda6 | 2/4/0 | C1 3/1/0 | more statements |

The reasons of the agents for each task that does not pass:

- bubbletea-18d6fa3b34: The trace-file block (3 lines) is moved from NewProgram to Run, not copied: after/ removes the source. It also needs a wrapper "if p.tracePath != \"\" {", a "defer f.Close()" line between its lines, and a tracePath to p.tracePath change, so C1 gives nothing usable and C2 would save 3 with-lines for 3 extra insert statements.
- ghostty-241a7bca3b: The 4 new tests are new text, not copies of a block in before/. The closest source, test "splitter 25", differs from the new tests in the name, the init string and one removed line (expectEqualStrings), so C1 gives an unusable exact copy (a later statement cannot edit it) and C2 allows one substitution, not three changes plus a line removal. Tests 3 and 4 have no source at all. Today is 2 statements and matched on the first try.
- hono-241ae4c72b: C1: the two new tests are new text, not exact copies of an existing block (different names, values and calls) C2: the new tests differ from the nearest existing test in more than one place; C2 allows only one substitution
- hono-720b566290: C1: the new mock branch and the new test are not exact copies; they share a shape with set-cookie/hop-by-hop but differ in url, 3 header lines and assertions C2: the nearest source (set-cookie branch) needs a url change and a 1-to-3 header line change; C2 allows one single-line substitution
- hono-f6aa913c3f: C1: the new PUT and not-found blocks are not exact copies: the PUT block drops `let` and changes the header value; the not-found block changes the header value C2: only the not-found block is one substitution away, but the 6 lines need a versioned span as source, a separating blank line the copy does not produce, and a place; saves 6 value lines for 1-2 spans and cannot reproduce after exactly; the PUT block needs 2 changes
- ohmyzsh-076d692dac: C1: the new fc -p lines are single lines that change quoting; no multi-line block is copied C2: single-line copies; typing the line costs the same as a copy statement
- okhttp-4e884abb1a: C1: KDoc and client= lines are new text, not copies of an existing block C2: no copied block
- phoenix-bbbf31dda6: C1: the 2 comment lines and the os_time line of the sign test are copied to the encrypt test, so the 3 typed with-lines go away, but the old day_ago line needs a delete, so statements rise from 2 to 3; the copy is only 3 lines, so little gain C2: the copied lines need no change, and C2 requires find, with and expect; C1 covers it

## Why the shape counter found too many tasks

`bench/shapes.py` finds each shape in the before and after text only. It
does not check if today's notation already has a short way to do the edit.

- Scope: the counter takes a line that occurs more than once in its file
  and once in its block. The form does not fit 10 of the 20 tasks. In
  most of these, each located line is already unique in its file, or a
  `sub` with `expect`, a region or `block indent` reaches it.
- In fastapi-23e4a10434, fastapi-f75181e4ad and ohmyzsh-076d692dac, the
  repeated line sits in no block with a unique head, so `within` cannot
  find it.
- In tinygrad-22ffff3258, scope removes 5 of 6 spans but adds
  4 statements. Each 2-line span becomes 2 scoped statements.
- Each: the counter takes the same block, deleted or inserted at 2 or more
  places. In tmux-377a810168 and tmux-fd82e25383, only some of the
  matching lines change, so `each` selects too many lines.
- In docker-python-6c812a5b75 and fastapi-5cd0678fb6, the lines are unique
  in each file. The `file` field already runs a statement once for each
  path.
- Copy: the counter takes a new block of 3 or more lines when its lines
  are at least 75% like a block of the before file that stays in place.
  Most new blocks differ from their source in names, values or lines.
  C1 copies exact text only, and C2 allows one substitution.
- A copy cannot take text that the same program inserts. Every statement
  sees the files as they were before the program.

## Notation problems in the check

The agents report 42 `tx exec` calls for 27 tasks. 14 tasks passed on the
first call. The agents report these causes:

- tx refuses a `where` text that ends in `{` for unbalanced braces
  (ghostty-5bc6588e43, tmux-fd82e25383). In phoenix-091fcb05bc it
  refused braces in `from`, `where` and `until`.
- An escaped `\{` in `find` also counts for the brace check (group 1).
- A plain-text `find` must be written as a regex (hono-7195c24860).
- The first `expect` count was wrong, and tx printed the real count
  (okhttp-6846f1f679).
- tx refuses two `sub` statements that change the same line
  (pydantic-d0ffa0951e).
- A blank line between two statements was missing (tmux-377a810168).
- `block indent` stops before the closing `end` of an Elixir block, so
  the replacement repeated it (phoenix-091fcb05bc).
- `replace` aligns each `with` line to the indent of the first target
  line. A region that starts at an indented line cannot give an
  unindented `def` (fastapi-f75181e4ad).
- `target { block para }` takes the whole run of non-blank lines around
  the head line, also the lines above it (group 1).

Braces are also the top named refusal class in the A/B runs of 2026-12-11:
52 of 272 refusals. Only the mixed class other (72) has more
(`bench/shapes.py transcripts`, counted again after 05a36f7).

## Recommendation

This is the recommendation of the main session. On 2026-12-12 the owner
agreed: build a concept only when the data proves a win. So copy is not
built (C3), and scope and each are dropped until new data shows a win.

- D-c: C3, no copy.
- Scope and each fail gate 1. The plan says to rework or drop a concept
  that fails the gate. Drop both from this plan.
- Keep `bench/shapes.py` and count the shapes again when the corpus grows.
- Put the effort into braces in anchor fields. Here they cost a try in at
  least 3 of 27 tasks, and they are a top refusal class in the A/B runs.

## Files

- `<task>/today.txn`: the program in today's notation. It gives `after/`.
- `<task>/scope.txn`, `each.txn`, `copy-c1.txn`: the program in the
  proposed form, where it fits. These do not parse yet.
- `results-g1.jsonl` to `results-g3.jsonl`: the notes of the agents.
- `verify.py`: runs each `today.txn` again and counts each program.
