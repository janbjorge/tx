# tx roadmap: 6 weeks, 3 milestones

Base: tx 0.3.0, 2026-12-10. Decisions: 2026-12-11. Team: one maintainer with agents.

Goal A: agents write correct edit programs on the first try. Goal H: humans can read the result of agent work. Size: S is less than 1 day, M is 1 to 3 days, L is more than 3 days. [I] marks an inference.

The Evidence column names five research reports in /tmp/txroadmap. They are not in the repo. CLS is about classic tools, LND about other projects, AUD is the audit of tx 0.3.0, and LANG and POS are the two draft roadmaps.

## Status

Checked on 2026-12-11 (week 1) on tx 0.4.0 (af7122c), with a release build and small test programs. Updated on 2026-12-15 on tx 0.7.2 (7054dbc): a sentence with a date is from that date. The numbers of the Haiku XL run come from [its summary](research/bench/2026-12-13-haiku-xl-350b8d1/summary.md) and from one-off scripts over its transcripts. Updated on 2026-12-23 for the call notation (c8dfd3a, [ADR-0011](docs/adr/0011-edit-programs-use-a-strict-notation.md)). Rates with an older date are for older notations.

| ID | Status | Evidence or gap |
|---|---|---|
| T1 | Done | 2026-12-23: the name is call notation. The name txn is dropped. |
| T2 | Closed | 2026-12-23: the call notation replaced the text rules. Text is exact, and tx does not align or reindent it. tx refuses a program that does not fit the notation, and no slip is read as its likely meaning. A backslash in a block is a backslash. The final newline and the line endings are T26. |
| T3 | Done | 2026-12-23: `tx find` has `-i`, `-g` and `-A N`, and `tx peek FILE brace:N` works. In [a live run](research/bench/2026-12-23-read-flags/README.md), refused calls fell from 30 to 1 in 120 runs for each build. Dropped: smart case, `-C N` and the hit count. |
| T4 | Started | 2026-12-23: the parser stops at the first syntax error and says what to write. When the syntax is right, one reply holds the error of each call that fails. A missing file gets a `note:` line but no `help:` line. |
| T5 | Not started | A rejected program does not show in `tx log` or `tx agents`. `tx log` has no `--all` option. |
| T6 | Done | 2026-12-20: the store stamps `staged_at_ms` and `done_at_ms` on each transaction. `tx log` shows the staged time in UTC, and `--json` gives both. `tx agents` gives the first and last time of each agent. Rows from before the change have 0. |
| T7 | Done | `bench/corpus.py check` passes. `bench/run.py` runs mode A for the tx arm. The A/B runs use 20 tasks from 12 repos. Their old arm (328714e) is the 0.3.0 baseline. 2026-12-15: the corpus has 10,097 tasks from 35 repos (350b8d1), and 6 of the 20 tasks are no longer in it. `bench/replay.py` runs the saved programs of a run on the current build (4ac4590). |
| T24 | Started | 2026-12-15: in the Haiku XL run, 14.9% of the tasks with a commit (1496/10073) had 2 or more accepted execs before the first commit. 12.1% of the tasks (1222/10097) used `undo`. `research/` has no page for the two shares yet. The decision on commit by default is open. |
| T16 | Not started | "nothing to commit" does not list the files of other actors. `tx status` does not show the actor. |
| T8 | Started | 2026-12-15: the harness runs the tx arm in mode A, on Haiku by default. The Haiku XL run has 10,097 tasks on tx 0.6.0: final pass 97.3% (9829) and first-try 83.3% (8408). Not done: the str_replace, apply_patch and sed arms, 4 or more model families, 3 seeds and mode B. `bench/run_ab.py` compares tx with native editing, but only on the 3 tasks of `bench/tasks.yml`. |
| T9 | Not started | There is no catalogue test. 2026-12-15: the notes of the reading rules have no rule id, and `bench/run.py` does not save the notes. |
| T10 | Done | 2026-12-20: tx uses the D7 codes. A failed selection or check exits 3, a CONFLICT exits 4 like STALE, and a failed save or write exits 5. `tx find` exits 1 on no match. Errors print to stderr. |
| T11 | Done | 2026-12-13: `create` makes a new file in the same transaction as other edits. It refuses a path that has a file, on disk or in a staged `create`. 2026-12-15: the Haiku XL run has 49 `create` tasks: final pass 91.8% (45) and first-try 87.8% (43). |
| T12 | Closed | 2026-12-23: tx does not change the indent of text (see T2). T25 can still give the rate for files with tabs. |
| T13 | Not started | An `insert` with no blank line between two functions gives no note. 2026-12-15: 51 of the 247 wrong results of the Haiku XL run differ from the commit only in blank lines. |
| T14 | Not started | There is no `tx report`. |
| T23 | Done | 2026-12-23: `tx help replace`, `delete`, `insert`, `move` and `create` print one page each. A live run measured the shorter `tx exec --help` before it landed. |
| T27 | Started | 2026-12-23: `delete_file` and `rename_file` stage with the other edits of a program, and `tx undo` brings the file back. Not done: the live run of 30 corpus commits. |
| T17 | Blocked | D2 is not met. It needs a live run of the full corpus on the call notation (T25). 2026-12-23: in [samples](research/bench/2026-12-23-xl-call/README.md), first-try was 89.9% (899/1000) for Haiku and 96.5% (193/200) for Sonnet. 2026-12-23: on 100 tasks in words, not in diffs, Haiku had 94 right with the first program accepted, and 99 right at the end. |
| T18 | Not started | There is no man page and no completion script. The help shows the value of `TX_AGENT`, for example `[env: TX_AGENT=alice]`. |
| T20 to T22 | Not started | T21 needs a new export, because 328714e removed `tx export`. |

D2: counted again on 2026-12-12 with the fixed `run.py` (d8f4646), the first-try pass on the standard 20 tasks was 8/40, 15/40 and 15/40 for the old, new and fix arms of [the A/B runs](https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-11-ab/REPORT.md), 16/40 for the insert arm on 31ce50a and 16/40 for [the baseline](https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-baseline/REPORT.md) on ea1750f. The target is 90%. The first counts (23, 23, 22, 20 and 28 of 40) took a refused program for an accepted one when the agent ran `tx diff` after `tx exec` in the same shell call.

D2 on 2026-12-15: the Haiku XL run gave 83.3% first-try (8408/10097) on tx 0.6.0. On 2026-12-14, tx got rules that read a program slip with one reading (D13). A replay of the first programs of the run on tx 0.7.2 (7054dbc) gives 90.5% (8923/9856). The replay cannot run 241 tasks, and they are not in this rate. The replay does not meet D2. We made the rules from these same programs, and a replay does not show what an agent does with the new notes. The replay shows 34 misreads: tx accepts a first program that it refused in the run, and the result is wrong. 33 of these tasks passed in the run after a retry. The replay marks 3 tasks as regressed. The commits 05477e8 and 633fc1f call such tasks replay artifacts. 635 first programs are still refused. For 35 of them, the harness refused the tool call before tx got it.

Work outside the plan:

- The daemon is gone. Each `tx` command runs in its own process, and the state is in the `.tx/` directory ([ADR-0012](docs/adr/0012-workspace-state-lives-in-a-tx-folder-behind-the-store-port.md)). `tx init` creates a workspace.
- `tx export` is gone (328714e).
- [The SQLite study](research/sqlite/2026-12-11-study.md) has the findings F1 to F10. Two commits change how tx uses the write lock (9038d03, 2294a66).
- The tag v0.4.0 marks the release of tx 0.4.0.
- The paper check of scope, each and copy found no win on most of their tasks, so none of them is built ([PAPER.md](https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-shapes/PAPER.md)).
- The tags v0.5.0 to v0.7.3 mark the next releases.
- Property tests and fuzz targets check the parser, the printer and `exec`, and CI runs them (86c8c78, ca64158, b369f88, 2033fec, a8ff44e).
- A fix stops a lost edit between two actors: a line that one actor deleted came back in an edit of the other (b3012f6). The property tests run two actors on one file with no agent (`crates/tx-app/src/fuzz_tests/actors.rs`). This covers a part of T20 [I].

## Decisions

D1. Goal A comes first. When time is short, we keep T8 and T17, and we cut goal H items first.

D2. T8 passes at 90% first-try success. Below 90%, we do not freeze the grammar. We change the grammar or the help, and we run T8 again.

D3. The edit language is txn. Program files use the suffix `.txn`. `tx txn <topic>` gives help for one verb, target or field. Each refusal names its topic. Docs write "txn" in full, because TXL is a different language. Replaced on 2026-12-22: the notation is the call notation, and the help command is `tx help <call>`.

D4. tx keeps the style of the file: line endings, byte order mark and final newline. When tx is in doubt, it refuses. tx changes agent text only by the same amount on each line, and then it prints a note. In `replace`, tx aligns the block to the indent of the first target line. In `insert` and `move`, tx prints a note when the first new line matches neither neighbour line. tx refuses a literal `\n` in `sub`. Tabs in a file with spaces give a note, and a missing blank line gives a note. Trailing spaces get no rule. Formatters stay outside tx. Changed on 2026-12-22: tx does not change agent text, so it does not align it either.

D5. Each text rule has an id, a description, one pure function and a table of test cases. The function returns keep, adjust with a note, or refuse with a help line. All rules are in one module with no IO, as a plain enum and match. A catalogue test checks that each rule has docs and a test case, and that each refusal has a help line. The log and the benchmark record the rules that fired.

D6. txn gets a `create` verb. It creates a file in the same transaction as other edits. It refuses a file that exists. The verb saves a round trip and puts the new file in the log.

D7. Exit codes: 0 is success. 1 means `tx find` found no match; it takes no flag, because agents, not humans, read the code.

D8 (trial). Humans review the result of a task, not each edit. In `tx watch`, agents edit faster than a person can review. T14 gives one report at the end of a task. Staged states stay, because agents need them: atomic programs, conflicts at edit time, and no half-finished edit in a build. Review verdicts are dropped. We check this decision again at the end of M2, with the T24 data.

D9. We keep every T8 result in `research/`, also bad results. Since 2026-12-14, [the benchmark guide](docs/benchmarks.md) is a public page in the book (6d7e33f).

D10. T18 can add `clap_complete` and `clap_mangen`.

D11. Review time of the maintainer is the limit. T20 to T22 move to after the 6 weeks.

D12. The benchmark corpus comes from real commits in permissive repos (T7). Each task stores the before and after files, the commit message, the licence and the date. Mode A gives the agent the real diff, and it measures only the edit language. D2 uses mode A. Mode B gives the agent only the commit message, and we report it. Filters remove bots, merges, reverts, agent commits, unclear licences and messages that contain the answer. A model gets a score only on tasks after its training cutoff. Benchmark runs never clone, and the runner works in one sandbox. Prior art: /tmp/txroadmap/6-bench-prior-art.md.

D13 (2026-12-14). tx reads a program slip when the slip has one reading, and the reply has a note. tx refuses a slip with two readings, as D4 says. [ADR-0011](docs/adr/0011-edit-programs-use-a-strict-notation.md) lists the rules. A rule ships only when the replay shows no regression and no misread from that rule. The property-test models must state the same rule. The replay did not show the YAML fault that baaaeac fixed. Replaced on 2026-12-22: the call notation has no reading rules.

Open:

- ADR-0002 (no AST) stays valid until T8 gives data.
- D2 names no model. It does not say if the measured rate or the lower limit of its interval must reach 90%. It sets no floor for final pass.
- Does the notation get a way to change the final newline and the line endings, or do these tasks leave the D2 count (T26)?
- Which harness gets the other T8 arms: `bench/run.py` or `bench/run_ab.py`?
- Does `exec` commit by default (T24)?

## M1, weeks 1-2: stop silent damage, build the harness

| ID | Item | Goal | Size | Needs | Done when | Evidence |
|---|---|---|---|---|---|---|
| T1 | Name the language | A | S | none | Done (D3). | LANG |
| T2 | D4 rules in the D5 module | A | M | none | The 3 misindent cases and the `\n` case of the audit give a note or a refusal. None stages silently. | AUD 1.1, 1.2 |
| T3 | Read fixes | A | M | none | `tx find` keeps the indent and has `-i`, smart case, `-g`, `-C N` and a hit count. `tx peek FILE brace:N` works. | AUD 1.6; CLS |
| T4 | All errors in one reply | A | M | none | The audit program with 3 errors is correct after 1 retry. A missing file gives a `help:` line. | AUD 1.3, 1.4 |
| T5 | Log the rejects | A, H | M | none | 3 rejects and 1 conflict show in `tx log --all`, `tx agents` and `--json`. | AUD 2.2 |
| T6 | Time, intent and summary in the log | H | M | none | Each row has a UTC time and a text. A reader names the files and verbs of 5 transactions from `tx log`. | AUD 2.3, 2.4 |
| T7 | Corpus and harness (D12) | A | L | none | `bench/corpus.py check` passes offline on a pilot of 3 repos. The runner gives mode A results for the tx arm. | LND 4; D12 |
| T24 | Measure exec before commit | A | S | T7 | We know the share of commits with 2 or more execs before them, and the share of sessions that use `undo`. This decides if `exec` commits by default. | D8 |
| T16 | Clear commit scope | H | S | none | "nothing to commit" lists the files of other actors. `tx status` shows the actor. | AUD 2.1 |

T2 comes first, because today tx can stage broken code and exit 0. T5 comes early, because the benchmark and the report use the rejects. T7 comes early, so a 0.3.0 baseline exists before T2 to T4 change the numbers.

## M2, weeks 3-4: measure and settle the grammar

| ID | Item | Goal | Size | Needs | Done when | Evidence |
|---|---|---|---|---|---|---|
| T8 | First-try benchmark | A | L | T2 to T5, T7 | A page in `research/` gives mode A first-try success, mode B results, rejects per task, silent-wrong rate and cost per task. It compares tx, str_replace, apply_patch and sed on 4 or more model families, with 3 seeds. It has the harness, the transcripts and a failure list. | LND 3, 4 |
| T9 | Rule and refusal catalogue | A | M | T4, T5 | First step, before T25: each note has a rule id, and `bench/run.py` saves the notes of each task. Then the D5 catalogue test passes, and each reject stores its rule id. | AUD 1.4; D13 |
| T10 | Exit codes (D7) | A | M | T3, T9 | A test runs one case for each D7 code on each subcommand. | CLS |
| T11 | `create` verb (D6) | A | M | T4, T9 | A move to a new module takes 1 exec, not 4. | AUD 1.7 |
| T12 | Insert indent and tabs | A | M | T2, T7 | T25 gives first-try for files with tabs and for files with no special property. No misread in the replay differs from the commit only in indent. | D4; Haiku XL run |
| T13 | Blank-line note | A | S | none | A `move` or `insert` with no blank line gives a note. | AUD 1.5 |
| T14 | End-of-task report (D8) | H | M | T5, T6 | The Stop hook and `tx report` print the files, a summary of each transaction, the intents, rejects, conflicts and fired rules. The text goes into a PR with no edits and no ANSI codes. | D8 |
| T25 | Live run for D2 | A | M | T9 first step | A live run of the corpus on the current build gives first-try, final pass and the notes that fired. A page in `research/` compares it with the Haiku XL run, task by task. | D2; D13 |
| T26 | Final newline and line endings | A | S | none | The open question is decided. Then the notation can change them, or the tasks that need a change are not in the D2 count. | Haiku XL run: 44 wrong results differ only in the final newline, and 0 of 6 CRLF tasks pass |

T8 tests the main claim and decides the freeze (D2). It runs after the M1 fixes, so it does not measure faults that we know. T9, T10 and T11 change what agents see, so they land before the freeze.

Changes on 2026-12-15: we add no reading rule before T25. The replay already shows 34 misreads, and the programs that are still refused mostly have a wrong locator, a wrong pattern or a slip with two readings [I]. T25 is the D2 check. T26 lands before the freeze, because it can change the grammar. T23 moves to after the 6 weeks: only 153 of 10,097 tasks made a third help call, and a shorter `tx exec --help` needs a live run of its own.

## M3, weeks 5-6: freeze

| ID | Item | Goal | Size | Needs | Done when | Evidence |
|---|---|---|---|---|---|---|
| T17 | Freeze the call notation | A | M | T8 to T12, T25, T26 | CI parses each example in `docs/exec.md` and prints it back with no change. A grammar change fails CI unless `docs/notation-v1.md` changes. `tx --version` shows the notation version. | CLS |
| T18 | Man page, completions, install page | H | M | T8, T9 | `man tx` and `tx completions zsh` work from a release build. Each option has help text. Help does not show `TX_AGENT` as a default. | AUD 2.8 |

If T8 is below 90%, T17 waits and the grammar work continues. When time is short, T14 becomes only the Stop hook text. We never cut T8 or T17.

## After the 6 weeks

| ID | Item | Done when |
|---|---|---|
| T20 | Benchmark with concurrent agents | 2, 4 and 8 scripted agents lose no edits silently, or the page lists each failure. |
| T21 | Agent Trace export | A transaction exports a record that the Agent Trace schema accepts. |
| T22 | Host recipes | Claude Code and Codex pass a smoke script, and the T14 report shows the work. |
| T23 | Topic help (D3) | `tx help <call>` prints the purpose, the layout, 2 examples and common refusals. A live run measures a shorter `tx exec --help` before it ships. T8 counts the help calls. |
| T27 | Delete a file | A call deletes a file in the same transaction as other edits, and `tx undo` brings it back. |

T15 is part of T14. T19 (review verdicts) is dropped (D8).

## Position

Goal A: the call notation is one canonical edit language with measured results (LND niche 1). Nobody has measured this yet, so the T8 result is the deliverable, good or bad.

Goal H: a readable report of agent work (LND niche 4). tx already stores the actor, intent, script and diff of each transaction. The gaps are summaries and rejects.

Concurrent agents (LND niche 3) support both goals. This is the only technical advantage of tx over neovain [I].

Not now: a safety layer over AST tools, because ADR-0002 says no AST. Large files, because stock tools were cheaper at 500 lines (LND niche 5).

tx is stronger in atomic programs over many files, version rebasing, conflict checks at edit time and one spelling for each edit [I]. The table shows where tx is weaker.

| Against | tx is weaker | Source |
|---|---|---|
| neovain, "Vim for agents" | neovain claims about 1.8k tokens against 30k for string-replace tools (vendor, unverified). tx has no measured number. Vim words are in training data. | https://neovain.dev/ |
| str_replace | No training exposure, no trial against it. | https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool |
| apply_patch (V4A) | V4A is trained into the models. A custom grammar scored 0% on untrained models (EDIT_INTERFACES.md). | https://cookbook.openai.com/examples/gpt4-1_prompting_guide |
| Aider formats | Aider publishes success rates. The newest entry is from 2025-10-03. | https://aider.chat/docs/leaderboards/ |
| CodeStruct, ast-mcp, agent-lsp | They rename by meaning. CodeStruct reports +1.2 to +5.0 points Pass@1 on SWE-Bench Verified. | https://arxiv.org/abs/2604.05407 ; https://github.com/mwillbanks/ast-mcp ; https://github.com/blackwell-systems/agent-lsp |
| Agent Trace, agentdiff | A standard export, and history after commit. | https://agent-trace.dev/ ; https://github.com/codeprakhar25/agentdiff |
| Worktrees, jj, AgentFS | They keep process and database state. A tx commit is not atomic across files. | https://slavakurilyak.com/posts/use-jujutsu-not-git ; https://github.com/tursodatabase/agentfs |

Anka got 99.9% parse success from a prompt alone, in a different domain, with one author (https://arxiv.org/abs/2512.23214). Grammar-constrained decoding can lower quality (https://arxiv.org/pdf/2604.03616). CRDTs leave 5 to 10% semantic conflicts. tx has the same gap, because it sees only lines (https://arxiv.org/html/2510.18893).

## Name check

We did one web search for each name, with no check of registries, trademarks or domains. No language uses txn, but many transaction libraries use "Txn". TXL is a 1985 language with a similar name (https://txl.ca/). Splice is the name of two languages and a Microsoft Research system (https://github.com/Open-Splice/Splice). Keyhole collides with Keyhole Markup Language (https://en.wikipedia.org/wiki/Keyhole_Markup_Language).

## Not verified

- The 2026 arXiv IDs come only from search results. EDIT_INTERFACES.md gives Cheng as 2604.27296, and CodeStruct is 2604.05407. Check both before you cite them.
- Many LND figures come from search snippets or vendors: EditBench, CoRenameAgent, DeltaBox, Cordon, Morph, ast-editor, neovain, and the 41.7% and 19.8% conflict rates.
- The 52 to 86% first-try range for new notations comes from AGENT_NOTATIONS.md. tx has no number.
- Nobody checked which scripts read exit code 2 today.
- CLS tested tx 0.2.0. We use CLS only where AUD ran the case again on 0.3.0.
- Nobody checked the Agent Trace fields, a Homebrew tap or the crates.io name `tx-cli`.
- No study shows that review of single hunks changes what humans accept.
- All sizes are estimates [I].
- No live run confirms the 90.5% first-try of the replay.
- One-off scripts counted the classes of wrong results, the misreads, the T24 shares and the rates by file property. The scripts are not in the repo.
