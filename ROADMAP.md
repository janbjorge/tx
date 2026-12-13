# tx roadmap: 6 weeks, 3 milestones

Base: tx 0.3.0, 2026-12-10. Decisions: 2026-12-11. Team: one maintainer with agents.

Goal A: agents write correct txn programs on the first try. Goal H: humans can read the result of agent work. Size: S is less than 1 day, M is 1 to 3 days, L is more than 3 days. [I] marks an inference.

The Evidence column names five research reports in /tmp/txroadmap. They are not in the repo. CLS is about classic tools, LND about other projects, AUD is the audit of tx 0.3.0, and LANG and POS are the two draft roadmaps.

## Status

Checked on 2026-12-11 (week 1) on tx 0.4.0 (af7122c), with a release build and small test programs.

| ID | Status | Evidence or gap |
|---|---|---|
| T1 | Decided | D3 records the name. The help text and `docs/exec.md` do not use the name txn yet. |
| T2 | Started | `replace` aligns its lines to the first target line (3fe94d5). A one-line value can hold braces, and tx refuses a value with two readings (3b08452). `insert` adds the target indent and a note when the first new line has no indent (31ce50a). Gaps: tx stages a `\n` in the `with` of a `sub` as two characters and exits 0. The D4 note for `insert` and `move` is not built. There is no D5 module and no rule id. |
| T3 | Started | `tx peek FILE --block brace:N` works, but `tx peek FILE brace:N` fails with `invalid span`. `tx find` has only `--max`. It removes the indent and gives no hit count. |
| T4 | Started | A program with 3 parse errors gets the 3 errors in one reply, each with a `help:` line. The errors of a run also come in one reply. A missing file gets a `note:` line but no `help:` line. |
| T5 | Not started | A rejected program does not show in `tx log` or `tx agents`. `tx log` has no `--all` option. |
| T6 | Started | A `tx log` row has the actor, the line counts, the files and the intent. It has no time, also not with `--json`. |
| T7 | Done | `bench/corpus.py check` passes. `bench/run.py` runs mode A for the tx arm. The A/B runs use 20 tasks from 12 repos. Their old arm (328714e) is the 0.3.0 baseline. |
| T24 | Not started | `research/` has no number for the two shares. |
| T16 | Not started | "nothing to commit" does not list the files of other actors. `tx status` does not show the actor. |
| T8 | Started | The harness runs the tx arm in mode A, on Sonnet by default. The A/B runs have 2 runs per arm. Not done: the str_replace, apply_patch and sed arms, 4 or more model families, 3 seeds and mode B. |
| T9 | Not started | There is no catalogue test. |
| T10 | Not started | The codes are not the D7 codes. Today: 0 ok, 2 conflict, mismatch or usage error, 3 request or I/O failure, 4 stale on disk. In `tx exec`, a bad program exits 3 and a failed selection exits 2. |
| T11 | Done | 2026-12-13: `create` makes a new file in the same transaction as other edits. It refuses a path that has a file, on disk or in a staged `create`. T8 has not measured it yet. |
| T12 | Not started | There is no code. |
| T13 | Not started | An `insert` with no blank line between two functions gives no note. |
| T14 | Not started | There is no `tx report`. |
| T23 | Started | There is no `tx txn`. A refusal prints the form of its verb. |
| T17 | Blocked | D2 is not met. |
| T18 | Not started | There is no man page and no completion script. The help shows the value of `TX_AGENT`, for example `[env: TX_AGENT=alice]`. |
| T20 to T22 | Not started | T21 needs a new export, because 328714e removed `tx export`. |

D2: counted again on 2026-12-12 with the fixed `run.py` (d8f4646), the first-try pass on the standard 20 tasks was 8/40, 15/40 and 15/40 for the old, new and fix arms of [the A/B runs](https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-11-ab/REPORT.md), 16/40 for the insert arm on 31ce50a and 16/40 for [the baseline](https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-baseline/REPORT.md) on ea1750f. The target is 90%. The first counts (23, 23, 22, 20 and 28 of 40) took a refused program for an accepted one when the agent ran `tx diff` after `tx exec` in the same shell call.

Work outside the plan:

- The daemon is gone. Each `tx` command runs in its own process, and the state is in the `.tx/` folder ([ADR-0012](docs/adr/0012-workspace-state-lives-in-a-tx-folder-behind-the-store-port.md)). `tx init` creates a workspace.
- `tx export` is gone (328714e).
- [The SQLite study](research/sqlite/2026-12-11-study.md) has the findings F1 to F10. Two commits change how tx uses the write lock (9038d03, 2294a66).
- The tag v0.4.0 marks the release of tx 0.4.0.
- The paper check of scope, each and copy found no win on most of their tasks, so none of them is built ([PAPER.md](https://github.com/janbjorge/tx/blob/c6f7f53/research/bench/2026-12-12-shapes/PAPER.md)).

## Decisions

D1. Goal A comes first. When time is short, we keep T8 and T17, and we cut goal H items first.

D2. T8 passes at 90% first-try success. Below 90%, we do not freeze the grammar. We change the grammar or the help, and we run T8 again.

D3. The edit language is txn. Program files use the suffix `.txn`. `tx txn <topic>` gives help for one verb, target or field. Each refusal names its topic. Docs write "txn" in full, because TXL is a different language.

D4. tx keeps the style of the file: line endings, byte order mark and final newline. When tx is in doubt, it refuses. tx changes agent text only by the same amount on each line, and then it prints a note. In `replace`, tx aligns the block to the indent of the first target line. In `insert` and `move`, tx prints a note when the first new line matches neither neighbour line. tx refuses a literal `\n` in `sub`. Tabs in a file with spaces give a note, and a missing blank line gives a note. Trailing spaces get no rule. Formatters stay outside tx.

D5. Each text rule has an id, a description, one pure function and a table of test cases. The function returns keep, adjust with a note, or refuse with a help line. All rules are in one module with no IO, as a plain enum and match. A catalogue test checks that each rule has docs and a test case, and that each refusal has a help line. The log and the benchmark record the rules that fired.

D6. txn gets a `create` verb. It creates a file in the same transaction as other edits. It refuses a file that exists. The verb saves a round trip and puts the new file in the log.

D7. Exit codes: 0 is success. 1 means `tx find --exit-status` found no match. 2 is a command-line error. 3 means the program or a check failed, so correct the program. 4 is a conflict or STALE, so read again and retry. 5 is an I/O failure, so report it. Codes 0 to 2 follow grep and clap. The hook and `docs/agents.md` change in the same commit.

D8 (trial). Humans review the result of a task, not each edit. In `tx watch`, agents edit faster than a person can review. T14 gives one report at the end of a task. Staged states stay, because agents need them: atomic programs, conflicts at edit time, and no half-finished edit in a build. Review verdicts are dropped. We check this decision again at the end of M2, with the T24 data.

D9. We keep every T8 result in `research/`, also bad results. There is no public page for now.

D10. T18 can add `clap_complete` and `clap_mangen`.

D11. Review time of the maintainer is the limit. T20 to T22 move to after the 6 weeks.

D12. The benchmark corpus comes from real commits in permissive repos (T7). Each task stores the before and after files, the commit message, the licence and the date. Mode A gives the agent the real diff, and it measures only the edit language. D2 uses mode A. Mode B gives the agent only the commit message, and we report it. Filters remove bots, merges, reverts, agent commits, unclear licences and messages that contain the answer. A model gets a score only on tasks after its training cutoff. Benchmark runs never clone, and the runner works in one sandbox. Prior art: /tmp/txroadmap/6-bench-prior-art.md.

Open: ADR-0002 (no AST) stays valid until T8 gives data.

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
| T9 | Rule and refusal catalogue | A | M | T4, T5 | The D5 catalogue test passes. Each reject stores its rule id. | AUD 1.4 |
| T10 | Exit codes (D7) | A | M | T3, T9 | A test runs one case for each D7 code on each subcommand. | CLS |
| T11 | `create` verb (D6) | A | M | T4, T9 | A move to a new module takes 1 exec, not 4. | AUD 1.7 |
| T12 | Full `]p` indent rule | A | M | T2, T7 | T8 gives one result for D4 and one for the full `]p` rule. | D4 |
| T13 | Blank-line note | A | S | none | A `move` or `insert` with no blank line gives a note. | AUD 1.5 |
| T14 | End-of-task report (D8) | H | M | T5, T6 | The Stop hook and `tx report` print the files, a summary of each transaction, the intents, rejects, conflicts and fired rules. The text goes into a PR with no edits and no ANSI codes. | D8 |
| T23 | Topic help (D3) | A | M | T9 | `tx txn <topic>` prints the purpose, the layout, 2 examples and common refusals. `tx exec --help` becomes a short overview. T8 counts the help calls. | D2 |

T8 tests the main claim and decides the freeze (D2). It runs after the M1 fixes, so it does not measure faults that we know. T9, T10, T11 and T23 change what agents see, so they land before the freeze.

## M3, weeks 5-6: freeze

| ID | Item | Goal | Size | Needs | Done when | Evidence |
|---|---|---|---|---|---|---|
| T17 | Freeze txn v1 | A | M | T8 to T12, T23 | CI parses each example in `docs/exec.md` and prints it back with no change. A grammar change fails CI unless `docs/notation-v1.md` changes. `tx --version` shows the txn version. | CLS |
| T18 | Man page, completions, install page | H | M | T8, T9 | `man tx` and `tx completions zsh` work from a release build. Each option has help text. Help does not show `TX_AGENT` as a default. | AUD 2.8 |

If T8 is below 90%, T17 waits and the grammar work continues. When time is short, T14 becomes only the Stop hook text. We never cut T8 or T17.

## After the 6 weeks

| ID | Item | Done when |
|---|---|---|
| T20 | Benchmark with concurrent agents | 2, 4 and 8 scripted agents lose no edits silently, or the page lists each failure. |
| T21 | Agent Trace export | A transaction exports a record that the Agent Trace schema accepts. |
| T22 | Host recipes | Claude Code and Codex pass a smoke script, and the T14 report shows the work. |

T15 is part of T14. T19 (review verdicts) is dropped (D8).

## Position

Goal A: txn is one canonical edit language with measured results (LND niche 1). Nobody has measured this yet, so the T8 result is the deliverable, good or bad.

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
