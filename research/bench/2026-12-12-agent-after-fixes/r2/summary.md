# Mode A trial summary

- tasks: 42
- final pass: 86% (36/42)
- first-try pass (pass and first exec ok): 38% (16/42)
- pass with no reject: 33% (14/42)
- cost total: USD 2.43
- duration total: 813s
- exec calls: 109, rejects: 48, help calls: 43, tool calls: 225, denied: 11
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.05 |
| bubbletea | 3 | 100% (3/3) | 33% (1/3) | 0.17 |
| docker-python | 1 | 100% (1/1) | 0% (0/1) | 0.12 |
| fastapi | 5 | 40% (2/5) | 20% (1/5) | 0.37 |
| ghostty | 3 | 100% (3/3) | 0% (0/3) | 0.19 |
| gleam | 3 | 100% (3/3) | 67% (2/3) | 0.11 |
| hono | 5 | 80% (4/5) | 40% (2/5) | 0.27 |
| ohmyzsh | 2 | 50% (1/2) | 50% (1/2) | 0.11 |
| okhttp | 4 | 100% (4/4) | 25% (1/4) | 0.28 |
| phoenix | 3 | 100% (3/3) | 33% (1/3) | 0.13 |
| pydantic | 3 | 100% (3/3) | 67% (2/3) | 0.23 |
| tinygrad | 3 | 100% (3/3) | 33% (1/3) | 0.22 |
| tmux | 5 | 80% (4/5) | 40% (2/5) | 0.20 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .1 | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .api | 1 | 100% (1/1) | 0% (0/1) | 0.10 |
| .c | 5 | 80% (4/5) | 40% (2/5) | 0.20 |
| .eex | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .ex | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| .exs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .go | 2 | 100% (2/2) | 0% (0/2) | 0.14 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 4 | 100% (4/4) | 25% (1/4) | 0.28 |
| .md | 3 | 100% (3/3) | 100% (3/3) | 0.10 |
| .mjs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .py | 9 | 89% (8/9) | 44% (4/9) | 0.63 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .template | 1 | 100% (1/1) | 0% (0/1) | 0.12 |
| .ts | 5 | 80% (4/5) | 40% (2/5) | 0.27 |
| .yml | 3 | 33% (1/3) | 33% (1/3) | 0.23 |
| .zig | 3 | 100% (3/3) | 0% (0/3) | 0.19 |
| .zsh | 2 | 50% (1/2) | 50% (1/2) | 0.11 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| Dockerfile | 1 | 100% (1/1) | 0% (0/1) | 0.12 |

## Rejects by error text

- 5x error: a version is valid only with `lines N..N`
- 4x error: `first` has a bad value in braces
- 4x error: a value of one line has no block
- 2x error: `last` has a bad value in braces
- 2x error: the text of `first` is empty
- 2x error: `where` has a bad value in braces
- 2x error: `lines N..N` needs a version
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: `where { // Initialize context and teardown channel. }` locates 2 lines of tea.go@v1
- 1x error: an empty value goes in a block
- 1x error: the pattern has 3 matches, not 4
- 1x OK tx#1 line 1: insert Dockerfile-windows.template@v2 1..4 (+4)
- 1x REVERTED tx#1
- 1x error: `first {` has no value
- 1x error: `last { PYTHONIOENCODING }` is not in line 13 of 3.16-rc/windows/windowsservercore-ltsc2022/Dockerfile@v1
- 1x error: `where { self._flat_dependant, }` locates 2 lines of fastapi/routing.py@v1
- 1x error: file .github/pr-push.yml does not exist
- 1x error: the replacement uses a group that the pattern does not define
- 1x error: file .github/pr-submit.yml does not exist
- 1x error: `with {` has no value
- 1x error: the pattern has 4 matches, not 2
- 1x error: file src/middleware/etag/digest.test.ts does not exist
- 1x error: `where { app.use('/etag/*', etag()) }` locates 17 lines of src/middleware/etag/index.test.ts@v9
- 1x error: `where { 93:_per_directory_history_directory="$HISTORY_BASE${PWD:A}/history" }` locates no line of plugins/per-di
- 1x error: `where { attemptLimit = 2, }` locates 2 lines of okhttp/src/jvmTest/kotlin/okhttp3/EchOnFakeNetworkTest.kt@v1
- 1x error: the pattern has 5 matches, not 1
- 1x error: the pattern has 9 matches, not 8
- 1x error: `file` has a bad value in braces
- 1x error: `where { conn = prepare.(conn, metadata) }` locates 2 lines of lib/phoenix/router.ex@v1
- 1x error: a line of the value of `with` has too little indent
- 1x REVERTED tx#2
- 1x error: `target` is not a field of a insert statement
- 1x error: expected `target`
- 1x error: the layout is not canonical

## Failures

- fastapi-8069eadf5e: tool_denied: Exit code 2 error: `where { self._flat_dependant, }` locates 2 lines of fastapi/routing.py@v1 --> program:4 | 4 | where { self._flat_dependant, } | ^^^^^^^^^^^^
- fastapi-b5e1562a1e: wrong_result: Exit code 3 error: `where` has a bad value in braces --> program:17 | 17 | where { runs-on: ubuntu-latest | ^^^^^^^^^^^^^^^^^^^^^^^^ note: write `where { VALUE 
- fastapi-5cd0678fb6: wrong_result: error: the replacement uses a group that the pattern does not define --> program:40 | 40 | with { ${{ steps.pr-submit.outputs.token }} } | ^^^^^^^^^^^^^^^^^^^^^
- hono-7195c24860: wrong_result: Exit code 3 error: file src/middleware/etag/digest.test.ts does not exist --> program:30 | 30 | file { src/middleware/etag/digest.test.ts } | ^^^^^^^^^^^^^^^^^^
- ohmyzsh-076d692dac: tool_denied: error: `where { 93:_per_directory_history_directory="$HISTORY_BASE${PWD:A}/history" }` locates no line of plugins/per-directory-history/per-directory-history.zs
- tmux-3f5478af5e: tool_denied: different tty.c
