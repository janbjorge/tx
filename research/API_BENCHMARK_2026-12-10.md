# Edit API transcript benchmark

This study measures avoidable text and commands in three edit workflows.
It separates existing API choices from possible API changes.
It records evidence and makes no architectural decision.

> **Note (2026-12-10).** The CLI removed the measured commands `replace`,
> `insert`, `delete`, `move`, and `sub` on this date.
> The JSON ops of `tx batch` keep the same operations.
> Only a binary built from the named revision runs the study.
> See "Reproduce".

## Method

- **[R]** The release binary used revision
  `57aa0c853aa8b3e049f791e9a11001bb70dc2110`.
  The operating system was macOS on Apple Silicon.
- **[R]** Ten workflow variants ran five times each in fresh temporary
  workspaces. All 50 runs passed the fixture tests.
- **[R]** Each variant produced the same complete fixture contents as its
  current-workflow baseline. The verification files stayed unchanged.
- **[R]** The runner checked that fixture files stayed unchanged before
  `tx commit`. It stopped each temporary daemon after the run.
- **[R]** `tiktoken 0.12.0` counted each CLI request and response separately.
  The encodings were `o200k_base` and `cl100k_base`.
  Requests include shell quoting and quoted heredoc delimiters.
- **[R]** Tables show median transcript counts across five runs.
  Token counts stayed constant within each variant.
  Some commit responses listed filenames in different orders.

These are transcript tokens, not model-billed tokens.
No language model selected or executed these edits.
Commands are CLI invocations, not model turns.
Counts exclude prompts, skills, reasoning, tool envelopes, repeated
conversation history, and fixture verification output.
The benchmark therefore cannot establish model success rates or dollar
savings.

The script uses three existing Python fixtures.
They cover a function correction, a three-file rename, and a cross-file
function move.
They do not represent every language, file size, or concurrent edit.

## Existing API results

**[R]** The current baseline uses the existing mock runner's tx workflows.
The alternatives use the same release binary without product changes.

| Task | Workflow | Calls | Request | Response | Total |
| --- | --- | ---: | ---: | ---: | ---: |
| Function fix | Current whole-block replacement | 4 | 170 | 255 | 425 |
| Function fix | Search only the named file | 4 | 172 | 255 | 427 |
| Function fix | Replace only changed statements | 4 | 112 | 257 | 369 |
| Three-file rename | Current span replacements | 8 | 190 | 495 | 685 |
| Three-file rename | Search only target files | 8 | 196 | 454 | 650 |
| Three-file rename | Scoped search and `sub --expect` | 3 | 33 | 171 | 204 |
| Function move | Current workflow | 8 | 122 | 443 | 565 |
| Function move | Search only the source file | 8 | 124 | 420 | 544 |
| Function move | Reuse the saved import version | 7 | 116 | 391 | 507 |
| Function move | One JSON batch | 6 | 147 | 391 | 538 |

Counts above use `o200k_base`.

**[R]** Selecting narrow replacement, substitution, and saved-version reuse
reduced the combined total from 1,675 to 1,080 tokens, or 35.5%.
The command count fell from 20 to 14.
With `cl100k_base`, the same totals were 1,652 and 1,063, or 35.7%.
The tokenizer choice did not change the ranking.

### Substitution removes the largest repetition

**[R]** The rename fell from 685 to 204 tokens, or 70.2%.
It needed three commands instead of eight.
The new workflow searched the three target files, substituted seven
whole-word matches, and committed.

```sh
tx find normalize_slug normalize.py catalog.py routes.py
tx sub '\bnormalize_slug\b' canonicalize_slug \
  normalize.py catalog.py routes.py --expect 7
tx commit
```

**[I]** This supports teaching the existing substitution API before adding
another rename operation.
It does not establish semantic rename safety.
Whole-file substitution uses current content and ignores `@vN`.
A known match count does not provide version-based conflict protection.
Versioned, scoped substitution remains appropriate when overlap rejection
is required.

### Smaller replacement bodies help without another selector

**[R]** Replacing three changed statements saved 56 tokens, or 13.2%,
against the whole-function replacement.
Both workflows read the complete function first.
The narrow replacement retained both boundary anchors.

**[R]** Restricting this function search added two request tokens without
reducing its result.
Restricting the rename search saved 35 tokens by excluding test-file hits.
Search scope does not reduce tokens when the original result is already
small.

### Saved versions remove a read

**[R]** The current move workflow reads the import line again after moving
an unrelated function.
Reusing its saved version removed that read.
Compared with scoped search alone, this saved 37 tokens and one command.
Normal rebasing accepted the original import coordinates.

**[R]** JSON batching removed one additional command but added 31 tokens
against the saved-version workflow.
The two edits became one atomic staged transaction.

**[I]** Batching can reduce orchestration and prevent partial staging.
This result does not support batching solely to reduce transcript tokens.
Separate commands do not provide the same atomicity.

## API changes to evaluate

These projections change recorded transcripts, not the binary.
They include the proposed option's request cost.
Each projection applies separately to its stated baseline.

| Baseline | Projected option | Tokens before / after | Calls before / after |
| --- | --- | ---: | ---: |
| Narrow function replacement | `--summary` | 369 / 313 | 4 / 4 |
| Saved-version move | `--summary` | 507 / 449 | 7 / 7 |
| Batched move | `--summary` | 538 / 478 | 6 / 6 |
| Narrow function replacement | Pattern-based block peek | 369 / 324 | 4 / 3 |
| Saved-version move | Pattern-based block peek | 507 / 481 | 7 / 6 |
| Batched move | Pattern-based block peek | 538 / 512 | 6 / 5 |

**[I]** An optional `--summary` could omit successful boundary views.
The projection retains each complete `OK` line, including version,
range, and snap information.
It retains failure context and leaves substitution output unchanged.
Savings were 11.2% to 15.2% across the projected workflows.
The experiment does not show whether missing boundary views cause extra
reads or missed mistakes in real agent sessions.
Keeping current output as the default would preserve existing callers.

**[I]** A pattern-based block peek could combine discovery and reading.
The proposed shape is:

```sh
tx peek pricing.py --find 'def calculate_order_total' --block indent
```

**[I]** The projection returns the existing full block view and version.
It removes one command and saves 26 to 45 tokens.
An implementation would need defined behavior for zero or multiple matches.
Requiring one match would avoid silently selecting the wrong definition.
The edit would still use the returned version and an anchor.
No AST parser or saved selection handle is necessary.

## Benchmark caveats found during the study

- **[R]** The existing mock report estimates tokens as bytes divided by
  four. Its reported 88.3% aggregate saving is not a tokenizer measurement.
- **[R]** Its native rename and move arms count whole-file rewrites.
  They do not represent an efficient narrow-read native editor.
  This study does not use them to claim superiority over native editing.
- **[R]** The existing tx rename arm does not use `sub`.
  Its move arm performs an unnecessary version-refresh read.
- **[R]** Repeated multi-file commits varied filename order.
  `resolve_commit_targets` collects dirty entries from a hash map.
  The study retains every raw transcript instead of hiding that variation.
- **[I]** A future model trial should compare improved workflows first.
  It should record task correctness, retries, actual usage, and extra reads.
  Fewer transcript tokens alone do not prove lower end-to-end cost.

## Reproduce

Build the named revision in a separate worktree.
The worktree keeps your current binary in place.

```sh
git worktree add ../tx-57aa0c8 57aa0c853aa8b3e049f791e9a11001bb70dc2110
cargo build --release --manifest-path ../tx-57aa0c8/Cargo.toml
```

Run the study from the current checkout.
The `--tx-bin` flag is required.
The study stops at start if the binary has no `tx sub` command.

```sh
TX_STUDY_BIN=../tx-57aa0c8/target/release/tx just bench-api-test
just bench-api --tx-bin ../tx-57aa0c8/target/release/tx --repeats 5
```

The `current` rows run frozen copies of the old mock tx workflows.
They live in `bench/study_api.py`.
The 88.3% estimate in the caveats came from `just bench --runner mock` at
the named revision.
The current `bench/run_ab.py` uses `tx exec` and does not reproduce it.

The study writes all repeated transcripts, counts, output digests, and
the binary digest to `target/bench-api/study.json`.
That generated file is ignored by Git.

Sources:

- [Study runner](../bench/study_api.py)
- [Study tests](../bench/test_study_api.py)
- [Existing A/B runner](../bench/run_ab.py)
- [Shared fixtures](../bench/fixtures.py)
- [Commit implementation](../crates/tx-app/src/workspace.rs)
- [Edit output contract](../docs/adr/0004-tx-is-a-cli-first-binary-with-a-live-watch-tui.md)
