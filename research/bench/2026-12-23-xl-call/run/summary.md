# Mode A trial summary

- tasks: 1000
- harness faults, left out: 0
- final pass: 99% (986/1000)
- first-try pass (pass and first exec ok): 90% (899/1000)
- pass with no reject: 89% (893/1000)
- cost total: USD 3.88
- duration total: 21345s
- exec calls: 1203, rejects: 113, help calls: 2082, tool calls: 7431, denied: 4
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 16 | 100% (16/16) | 100% (16/16) | 0.05 |
| bubbletea | 30 | 93% (28/30) | 90% (27/30) | 0.14 |
| deno | 34 | 97% (33/34) | 79% (27/34) | 0.16 |
| django | 34 | 100% (34/34) | 88% (30/34) | 0.12 |
| fastapi | 23 | 100% (23/23) | 83% (19/23) | 0.10 |
| flask | 4 | 100% (4/4) | 100% (4/4) | 0.01 |
| fmt | 38 | 100% (38/38) | 89% (34/38) | 0.14 |
| fzf | 31 | 97% (30/31) | 90% (28/31) | 0.13 |
| ghostty | 30 | 97% (29/30) | 87% (26/30) | 0.10 |
| gleam | 27 | 100% (27/27) | 93% (25/27) | 0.10 |
| helm | 25 | 100% (25/25) | 96% (24/25) | 0.09 |
| hono | 39 | 100% (39/39) | 97% (38/39) | 0.14 |
| httpx | 4 | 100% (4/4) | 75% (3/4) | 0.02 |
| laravel | 37 | 100% (37/37) | 89% (33/37) | 0.13 |
| nushell | 31 | 97% (30/31) | 94% (29/31) | 0.14 |
| ohmyzsh | 33 | 100% (33/33) | 100% (33/33) | 0.09 |
| okhttp | 17 | 100% (17/17) | 76% (13/17) | 0.07 |
| phoenix | 37 | 100% (37/37) | 92% (34/37) | 0.15 |
| postgrest | 40 | 98% (39/40) | 82% (33/40) | 0.14 |
| prometheus | 28 | 96% (27/28) | 89% (25/28) | 0.11 |
| pydantic | 39 | 97% (38/39) | 87% (34/39) | 0.16 |
| rails | 36 | 100% (36/36) | 86% (31/36) | 0.13 |
| react | 38 | 100% (38/38) | 95% (36/38) | 0.14 |
| ruff | 37 | 100% (37/37) | 86% (32/37) | 0.16 |
| snacks-nvim | 49 | 100% (49/49) | 96% (47/49) | 0.22 |
| spring-boot | 33 | 100% (33/33) | 97% (32/33) | 0.09 |
| svelte | 32 | 100% (32/32) | 91% (29/32) | 0.11 |
| tailwindcss | 16 | 100% (16/16) | 81% (13/16) | 0.08 |
| terraform-aws-vpc | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| tinygrad | 50 | 96% (48/50) | 88% (44/50) | 0.22 |
| tmux | 36 | 94% (34/36) | 86% (31/36) | 0.14 |
| tokio | 33 | 100% (33/33) | 94% (31/33) | 0.14 |
| vapor | 5 | 100% (5/5) | 100% (5/5) | 0.02 |
| vite | 37 | 97% (36/37) | 86% (32/37) | 0.14 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .1 | 4 | 100% (4/4) | 75% (3/4) | 0.01 |
| .ac | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .adoc | 3 | 100% (3/3) | 100% (3/3) | 0.01 |
| .bash | 2 | 100% (2/2) | 100% (2/2) | 0.01 |
| .c | 23 | 96% (22/23) | 87% (20/23) | 0.09 |
| .cabal | 4 | 100% (4/4) | 75% (3/4) | 0.01 |
| .cc | 16 | 100% (16/16) | 81% (13/16) | 0.08 |
| .cpp | 1 | 100% (1/1) | 100% (1/1) | 0.01 |
| .css | 8 | 100% (8/8) | 100% (8/8) | 0.04 |
| .editorconfig | 2 | 100% (2/2) | 100% (2/2) | 0.00 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .envrc | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .ex | 20 | 100% (20/20) | 90% (18/20) | 0.09 |
| .exs | 9 | 100% (9/9) | 89% (8/9) | 0.03 |
| .fish | 6 | 100% (6/6) | 83% (5/6) | 0.02 |
| .gitattributes | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .go | 81 | 99% (80/81) | 94% (76/81) | 0.32 |
| .golden | 2 | 0% (0/2) | 0% (0/2) | 0.04 |
| .gotmpl | 2 | 100% (2/2) | 100% (2/2) | 0.01 |
| .gradle | 19 | 100% (19/19) | 95% (18/19) | 0.04 |
| .h | 27 | 100% (27/27) | 85% (23/27) | 0.11 |
| .heex | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .hs | 9 | 100% (9/9) | 78% (7/9) | 0.04 |
| .html | 4 | 100% (4/4) | 100% (4/4) | 0.02 |
| .java | 6 | 100% (6/6) | 100% (6/6) | 0.03 |
| .java-version | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .js | 60 | 98% (59/60) | 92% (55/60) | 0.25 |
| .json | 11 | 100% (11/11) | 100% (11/11) | 0.04 |
| .json5 | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .jsonc | 3 | 100% (3/3) | 100% (3/3) | 0.01 |
| .kt | 7 | 100% (7/7) | 71% (5/7) | 0.03 |
| .kts | 2 | 100% (2/2) | 100% (2/2) | 0.00 |
| .lua | 28 | 100% (28/28) | 100% (28/28) | 0.09 |
| .md | 165 | 98% (161/165) | 86% (142/165) | 0.71 |
| .mjs | 1 | 100% (1/1) | 100% (1/1) | 0.01 |
| .mts | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .nix | 11 | 100% (11/11) | 64% (7/11) | 0.04 |
| .nu | 2 | 100% (2/2) | 100% (2/2) | 0.01 |
| .out | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .php | 36 | 100% (36/36) | 89% (32/36) | 0.13 |
| .po | 4 | 100% (4/4) | 100% (4/4) | 0.01 |
| .properties | 4 | 100% (4/4) | 100% (4/4) | 0.01 |
| .py | 104 | 98% (102/104) | 85% (88/104) | 0.47 |
| .rb | 37 | 100% (37/37) | 86% (32/37) | 0.14 |
| .rs | 109 | 98% (107/109) | 88% (96/109) | 0.50 |
| .rst | 6 | 100% (6/6) | 100% (6/6) | 0.02 |
| .sh | 11 | 100% (11/11) | 91% (10/11) | 0.04 |
| .sql | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .stub | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .svelte | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .swift | 9 | 100% (9/9) | 89% (8/9) | 0.03 |
| .test | 4 | 75% (3/4) | 25% (1/4) | 0.02 |
| .tf | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .toml | 12 | 92% (11/12) | 92% (11/12) | 0.03 |
| .ts | 92 | 98% (90/92) | 87% (80/92) | 0.40 |
| .tsx | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .tt | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .txt | 22 | 100% (22/22) | 91% (20/22) | 0.08 |
| .work | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .xml | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| .y | 2 | 100% (2/2) | 100% (2/2) | 0.01 |
| .yaml | 25 | 100% (25/25) | 76% (19/25) | 0.10 |
| .yml | 64 | 98% (63/64) | 92% (59/64) | 0.21 |
| .zig | 15 | 93% (14/15) | 87% (13/15) | 0.05 |
| .zsh | 20 | 100% (20/20) | 100% (20/20) | 0.06 |
| .zsh-theme | 3 | 100% (3/3) | 100% (3/3) | 0.01 |
| AUTHORS | 1 | 100% (1/1) | 0% (0/1) | 0.00 |
| Dockerfile | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| Makefile | 3 | 67% (2/3) | 67% (2/3) | 0.01 |
| VERSION | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| _ember-cli | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| _rails | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| _redirects | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| ghostty-integration | 1 | 100% (1/1) | 100% (1/1) | 0.00 |
| install | 2 | 100% (2/2) | 100% (2/2) | 0.01 |
| mkdocs | 2 | 100% (2/2) | 100% (2/2) | 0.01 |

## Rejects by error text

- 18x error: replace has no argument find here
- 7x error: new is empty
- 6x error: the quotes of new stand on their own lines, with the code between them
- 6x error: new holds an escaped """, and a raw block keeps the backslash
- 3x error: after takes a raw block, found `"bottom",`
- 3x error: `old` is not in docs/en/docs/tutorial/bigger-applications.md
- 3x error: the block of old has no closing line
- 3x error: after takes a raw block, found `at="bottom",`
- 2x error: the quotes of before stand on their own lines, with the code between them
- 2x error: the quotes of old stand on their own lines, with the code between them
- 2x error: old holds an escaped """, and a raw block keeps the backslash
- 1x error: replace and replace change the same line, cli/npm/installer/local.rs:726
- 1x error: before takes a raw block, found `"""`
- 1x error: `old` is in 2 places of tests/node_compat/run_all_test_unmodified.ts: lines 123, 342
- 1x error: `after` is in 2 places of tests/unit/fetch_test.ts: lines 1262, 1453
- 1x error: `old` is not in testdata/TestClearMsg/clear_screen.golden
- 1x error: replace has no argument old here
- 1x error: `old` is not in tests/conftest.py
- 1x error: `old` is in 2 places of include/fmt/xchar.h: lines 219, 301
- 1x error: `old` is in 2 places of shell/key-bindings.fish: lines 107, 176
- 1x error: replace and replace change the same line, README.md:46
- 1x error: `after` is not in macos/Sources/Ghostty/Surface View/SurfaceView.swift with this indent
- 1x error: `old` is in 2 places of CHANGELOG.md: lines 392, 403
- 1x error: `after` is in 2 places of tests/Bus/BusBatchTest.php: lines 295, 336
- 1x error: `old` is not in src/Illuminate/Support/Number.php
- 1x error: `after` is not in tests/Container/ContextualAttributeBindingTest.php
- 1x error: `after` is in 2 places of tests/Process/ProcessTest.php: lines 1203, 1215
- 1x error: `after` is in 2 places of src/run.rs: lines 89, 168
- 1x error: `after` is in 2 places of src/run.rs: lines 88, 167
- 1x error: `old` is in 2 places of okhttp-testing-support/src/test/kotlin/okhttp3/sockets/FakeTlsTest.kt: lines 202, 258
- 1x error: `old` is in 2 places of .github/workflows/build.yml: lines 387, 634
- 1x error: `old` is in 2 places of .github/workflows/build.yml: lines 386, 633
- 1x error: `old` is in 2 places of .github/workflows/build.yml: lines 384, 631
- 1x error: `old` is in 2 places of .github/workflows/build.yml: lines 390, 637
- 1x error: `old` is in 6 places of .github/workflows/build.yml: lines 111, 151, 185, 211, 238, 257
- 1x error: `old` is in 2 places of .github/workflows/build.yml: lines 109, 183
- 1x error: `old` is in 2 places of .github/workflows/build.yml: lines 107, 181
- 1x error: `old` is in 3 places of android-test/src/androidTest/java/okhttp/android/test/OkHttpTest.kt: lines 221, 306, 952
- 1x error: `old` is in 3 places of test/phoenix/integration/long_poll_channels_test.exs: lines 325, 439, 587
- 1x <tool_use_error>InputValidationError: Bash failed due to the following issue:
- 1x error: replace and replace change the same line, .github/workflows/test.yaml:116
- 1x error: `old` is not in src/hasql/Hasql/Notifications.hs
- 1x error: `after` is not in promql/promqltest/testdata/native_histograms.test
- 1x error: `old` is in 5 places of promql/engine.go: lines 1171, 1456, 1585, 3142, 3332
- 1x error: the program has no edit
- 1x error: `after` is in 4 places of actionview/test/template/form_helper_test.rb: lines 1423, 1429, 1435, 1465
- 1x (eval):7: unmatched '
- 1x error: `after` is in 2 places of actionview/test/template/lookup_context_test.rb: lines 98, 111
- 1x error: `old` is not in packages/react-reconciler/src/ReactFiberTreeReflection.js
- 1x error: `old` is not in packages/react-reconciler/src/ReactFiberCommitWork.js with this indent
- 1x error: the pattern has no match in packages/react-reconciler/src/__tests__/ReactPerformanceTrack-test.js
- 1x error: the pattern has no match in packages/shared/ReactPerformanceTrackProperties.js
- 1x error: `old` is in 2 places of crates/red_knot_python_semantic/resources/mdtest/annotations/annotated.md: lines 81, 93
- 1x error: `old` is not in crates/ty_python_semantic/resources/mdtest/class/super.md
- 1x error: to is the same path as file
- 1x error: find is one line, with its quotes on that line
- 1x error: `old` is not in docs/picker.md
- 1x error: before takes a raw block, found `"## `$state.raw`",`
- 1x error: `after` is in 2 places of packages/@tailwindcss-node/src/optimize.ts: lines 61, 106
- 1x error: `after` is in 2 places of .github/workflows/issue-triage.lock.yml: lines 1022, 1368
- 1x error: `old` is in 2 places of test/unit/test_assign.py: lines 39, 49
- 1x error: the block of new has no closing line
- 1x error: `after` is in 2 places of tty.c: lines 1981, 2019
- 1x error: `after` is in 2 places of tmux.1: lines 9148, 9157
- 1x error: `old` is in 2 places of tokio/src/runtime/runtime.rs: lines 168, 217
- 1x error: replace and replace change the same line, docs/blog/announcing-vite5-1.md:87
- 1x error: `after` is not in tokio/src/net/unix/pipe.rs
- 1x error: `after` is in 2 places of packages/vite/src/node/config.ts: lines 1714, 1794
- 1x error: `after` is in 5 places of packages/vite/src/node/plugins/resolve.ts: lines 674, 743, 783, 1168, 1216

## Failures

- bubbletea-b958dc7e24: wrong_result: different testdata/TestClearMsg/clear_screen.golden
- deno-30cf1f4162: wrong_result: different ext/node/polyfills/perf_hooks.js
- bubbletea-72ca5f4e6b: wrong_result: Exit code 3 error: `old` is not in testdata/TestClearMsg/clear_screen.golden --> program:3 | 3 | old=r""" | ^^^^^^^^ note: line 1 holds a control character that
- fzf-d7db7fc132: wrong_result: different README.md
- ghostty-5a84afef29: wrong_result: different src/main_c.zig
- nushell-55c7246830: wrong_result: different crates/nu-parser/fuzz/Cargo.toml
- postgrest-c232e97f80: wrong_result: different CHANGELOG.md
- prometheus-895958a6fb: wrong_result: Exit code 3 error: the quotes of new stand on their own lines, with the code between them --> program:6 | 6 | new=r"""- [BUGFIX] PromQL: Fix a panic in range se
- pydantic-12c94d9753: wrong_result: Exit code 3 error: new holds an escaped """, and a raw block keeps the backslash --> program:55 | 55 | new=r""" | ^^^^^^^^ help: write """ in the code with no b
- tinygrad-9d0383634d: wrong_result: different .github/actions/setup-tinygrad/action.yml
- tinygrad-a19d689481: wrong_result: different test/unit/test_dtype_spec.py
- tmux-1d7021130d: tool_denied: different regress/Makefile
- tmux-ad74c5ed7f: wrong_result: different grid.c
- vite-e899bc7c73: wrong_result: different playground/worker/__tests__/iife/worker-iife.spec.ts
