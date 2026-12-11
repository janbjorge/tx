# F: retest of the new txn rules with Sonnet

TL;DR
- Test 1 (single shot, N1 = new help, real new binary): PASS 19 and 22 of 30 (run 1, run 2). E had N0 7 and 10, NG 13 and 7, NP 12 and 16.
- LOUD 10 and 7. FAIL 1 and 1; both FAIL are indent-only (the writer dropped the base indent of an `insert` block). No framing FAIL, no meaning FAIL.
- The top LOUD class is now "braces do not match" (7 of 17): the writer wrote an unbalanced one-line value. The refusal shows both readings. The old "one line has no block" class fell to 2.
- Test 2 (agentic, mode A, auto, same 20 tasks): final pass 19 of 20 (baseline 17), first try 13 (baseline 10), pass with no reject 9 (9), 24 rejects in 78 exec calls (26 in 79), USD 1.56 (1.57).
- The one task still lost (ghostty-e8b858cc66) ended with tool_denied, as in the baseline. Inference: a heredoc that the permission setup denied, not a tx fault.
- Both tests: the new build was used (proof in section 3). Total cost USD 2.9758 (budget 6). Differences of 2 to 3 tasks on n = 20 are within noise (inference); the 19/22 vs 7/10 gap in test 1 is large, but the N1 spec and examples differ from N0 too (section 2).

## 1. Setup
- Binary: target/release/tx (tx 0.3.0), built with `cargo build --release -p tx-cli` from the uncommitted working tree. No cargo install. Every TX_ROOT is a fresh dir under /tmp.
- `tx exec --help` does not point to other help topics; N1's spec is that one text.

## 2. Test 1, single shot
Method as E: harness /tmp/txroadmap/framing/paper/paper.py (imported, not edited), same 30 tasks and shuffle, same prompt shape (spec + commit message + diff + before-file windows), `claude -p --model sonnet --tools ""`, same flags, last fenced block scored. N1 spec = the real new help, cut the same way as N0 (intro, layout and field text, verb templates, TARGET/PLACE/SCOPE, fields; Exit codes and heredoc dropped; sentence "An empty value line is an empty line" and the "Files and versions" tail kept). Examples: example 1 verbatim from the new help; examples 2 and 3 as in N0, except the insert in example 3 uses a one-line brace value `with { const opts = { retries: 3 }; }`. All 3 examples ran on the real new tx, exit 0 (n1.py exval). Spec 5039 chars (N0 4652). Scoring: the raw block goes to the real new tx in a sandbox copy of before/, commit, byte compare with after/ (no simulator).

| run | PASS | LOUD | FAIL | cost USD |
|---|---|---|---|---|
| N1 run 1 | 19 | 10 | 1 | 0.9733 |
| N1 run 2 | 22 | 7 | 1 | 0.4399 |
| E N0 run 1 / run 2 | 7 / 10 | 18 / 15 | 5 / 5 | |
| E NG run 1 / run 2 | 13 / 7 | 13 / 15 | 4 / 8 | |
| E NP run 1 / run 2 | 12 / 16 | 15 / 10 | 3 / 4 | |

E's LOUD counts are parser plus real tx. Zero isolation leaks and zero multi-block replies in both N1 runs. Run 1 cost more than run 2 (inference: longer replies; I did not check).

### LOUD classes (real messages, first line)
| class | run 1 | run 2 | real message |
|---|---|---|---|
| braces do not match | 3 | 4 | error: the value of `where` has braces that do not match; note: tx read "..." as the text between " { " and the last " }" |
| layout not canonical (spaces on an empty line in a block) | 3 | 0 | error: the layout is not canonical; remove the spaces from this empty line; tx returns the corrected program |
| one line has no block | 2 | 0 | error: a value of one line has no block; help: write with { cygwin|... } |
| too little indent | 1 | 0 | error: a line of the value of `with` has too little indent; help: start each value line with 4 spaces, two more than `with` |
| pattern count wrong (meaning) | 1 | 0 | error: the pattern has 12 matches, not 10 |
| pattern matches nothing (meaning) | 0 | 1 | error: the pattern has no match in utf8-combined.c |
| empty value goes in a block | 0 | 1 | error: an empty value goes in a block; the block holds one empty line; help: write with { } |
| ends with a space | 0 | 1 | error: the value of `find` ends with a space or a tab (a one-line value cannot ...) |

"braces do not match" tasks: hono-28e8572cd2 (both runs), ghostty-e8b858cc66 (both), okhttp-30aa589761 (run 1), hono-241ae4c72b and bubbletea-8897dd7d19 (run 2). Each is an unbalanced one-line value such as `where { it('...', () => { }`; the writer did not apply the "different number of { and }" exception. The refusal names the two readings; one retry would fix it (inference: not measured).

### FAIL, by hand
| run | task | what differs | class |
|---|---|---|---|
| 1 | hono-241ae4c72b | an `insert` block (`place { before line }`) was written at 4 spaces (margin only); the file wants it 4 more deeper (inside `describe`). Every inserted line is short by the base indent. | indent |
| 2 | okhttp-30aa589761 | the same on an `insert` block: the new test function got 0 base indent, the file wants 2 | indent |

0 framing, 0 meaning. Both are `insert`, which D4 does not align (D4 covers `replace`). Inference: aligning `insert` to the neighbour line would fix both.

## 3. Test 2, agentic
Command (the same flags as the baseline, which ran with permission mode auto; the baseline file research/bench/2026-12-11-trial-permdefault used default):
`uv run --no-project --python 3.14 --script bench/run.py --permission-mode auto --tasks <the 20 baseline task ids> --out research/bench/2026-12-11-guard/trial`
run.py prepends target/release to PATH itself and rebuilds tx-cli first. I read `jobs` default 4, model sonnet, `--max-budget-usd 1`, tools Bash, allowed `Bash(tx:*)`, DENY list, `--safe-mode`, no slash commands, from run.py. I checked the baseline's init event: permissionMode auto.
Proof of the new build, in a fresh sandbox with PATH = target/release first: `which tx` printed target/release/tx, and a program with `with { echo ${1} }` returned exit 0, committed, file read `echo ${1}`. The baseline's own reject "a value with braces goes in a block" (6x) is gone: that message is absent from the new rejects. I did not run the old binary (it is not kept).

| metric | baseline | new |
|---|---|---|
| final pass | 17/20 | 19/20 |
| first-try ok (pass and first exec ok) | 10/20 | 13/20 |
| pass with no reject | 9/20 | 9/20 |
| exec calls | 79 | 78 |
| rejects | 26 | 24 |
| help calls | 20 | 20 |
| denied tool calls | 16 | 21 |
| cost USD | 1.57 | 1.5625 |

Rejects by message class (new run; counts from summary.md):
- 9x `lines N..N` needs a version (baseline 4)
- 5x the value of `last` has braces that do not match (new; baseline had 6x "a value with braces goes in a block" plus 5 "bad value in braces")
- 2x bad value in braces (`first`, `last`: value does not close with " }" on its line; baseline 5)
- 2x a line of the value of `with` has too little indent (baseline 5)
- 1x `last { } }` not in line 75 (a wrong anchor; meaning)
- 1x the pattern has 4 matches, not 2; 1x the pattern has 33 matches, not 1
- 1x the number in `expect` must be a whole number above 0
- 1x the value of `place` has braces that do not match
- 1x OK line (a counted success line, as in the baseline table)

Reading (inference): the new rules removed the "braces go in a block" class and cut "too little indent" from 5 to 2, but the agent now trips more on the file version (9 vs 4) and on unbalanced one-line braces. The reject total is nearly flat (24 vs 26), so first-try and final pass gained, no-reject did not. The note "tx aligned 2 new lines to the indent of line 69" shows in the ghostty transcript, so D4 fired in the agent run.
Remaining failure: ghostty-e8b858cc66, tool_denied. The last call (an `insert` with a `where { test \...` line) was denied by the permission layer; the files differ. The baseline failed the same task the same way. The other 2 baseline failures (bubbletea-351d2159f8, pydantic-7d5a754994) passed now.
Noise: one run per task, n = 20. Do not read 17 vs 19 as proved.

## 4. Cost
Test 1: 0.9733 + 0.4399 = 1.4132. Test 2: 1.5625. Total USD 2.9758, under the USD 6 stop. (Computed with python3 from the result files.)

## 5. Not verified
- Test 1 compares to E's numbers, but E's NG and NP used a simulator and different example sets; N1 differs from N0 in spec text too (new wording, a one-line brace example), so the gain is not from one cause.
- The ghostty denial reason is read from the transcript text, not tested.
- Sonnet only, one run each in test 2; mode A only.

## 6. Files
- /tmp/txroadmap/framing/retest/n1.py (driver: specs, exval, run, score), N1-spec.md, prompts/, out/run1.jsonl, run2.jsonl, score1.json, score2.json
- Repo copies: research/bench/2026-12-11-guard/single-shot/ and research/bench/2026-12-11-guard/trial/ (results.jsonl, summary.md, transcripts/)
