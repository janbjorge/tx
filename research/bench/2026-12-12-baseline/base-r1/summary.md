# Mode A trial summary

- tasks: 42
- final pass: 93% (39/42)
- first-try pass (pass and first exec ok): 29% (12/42)
- pass with no reject: 26% (11/42)
- cost total: USD 3.20
- duration total: 1044s
- exec calls: 146, rejects: 85, help calls: 43, tool calls: 263, denied: 7
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 50% (1/2) | 0.06 |
| bubbletea | 3 | 100% (3/3) | 33% (1/3) | 0.24 |
| docker-python | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| fastapi | 5 | 60% (3/5) | 20% (1/5) | 0.48 |
| ghostty | 3 | 100% (3/3) | 0% (0/3) | 0.23 |
| gleam | 3 | 100% (3/3) | 33% (1/3) | 0.12 |
| hono | 5 | 80% (4/5) | 0% (0/5) | 0.46 |
| ohmyzsh | 2 | 100% (2/2) | 50% (1/2) | 0.14 |
| okhttp | 4 | 100% (4/4) | 25% (1/4) | 0.43 |
| phoenix | 3 | 100% (3/3) | 67% (2/3) | 0.20 |
| pydantic | 3 | 100% (3/3) | 33% (1/3) | 0.20 |
| tinygrad | 3 | 100% (3/3) | 33% (1/3) | 0.34 |
| tmux | 5 | 100% (5/5) | 40% (2/5) | 0.22 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .1 | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .api | 1 | 100% (1/1) | 0% (0/1) | 0.11 |
| .c | 5 | 100% (5/5) | 40% (2/5) | 0.22 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .ex | 1 | 100% (1/1) | 0% (0/1) | 0.14 |
| .exs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .go | 2 | 100% (2/2) | 0% (0/2) | 0.21 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 4 | 100% (4/4) | 25% (1/4) | 0.43 |
| .md | 3 | 100% (3/3) | 0% (0/3) | 0.16 |
| .mjs | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| .py | 9 | 100% (9/9) | 33% (3/9) | 0.81 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .template | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| .ts | 5 | 80% (4/5) | 0% (0/5) | 0.46 |
| .yml | 3 | 33% (1/3) | 33% (1/3) | 0.25 |
| .zig | 3 | 100% (3/3) | 0% (0/3) | 0.23 |
| .zsh | 2 | 100% (2/2) | 50% (1/2) | 0.14 |
| CODEOWNERS | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| Dockerfile | 1 | 100% (1/1) | 0% (0/1) | 0.07 |

## Rejects by error text

- 8x error: a value of one line has no block
- 7x error: the value of `first` has braces that do not match
- 5x error: a version is valid only with `lines N..N`
- 4x error: `last` has a bad value in braces
- 4x error: the value of `where` has braces that do not match
- 4x error: `first` has a bad value in braces
- 4x error: the value of `last` has braces that do not match
- 3x error: expected `target`
- 2x error: the value of `find` has braces that do not match
- 2x error: the pattern has 2 matches, not 1
- 2x error: `with {` has no value
- 2x error: the layout is not canonical
- 2x error: expected `first`
- 2x error: `where` has a bad value in braces
- 2x error: the value of `until` has braces that do not match
- 1x error: an empty value goes in a block
- 1x error: the pattern has no match in tea.go
- 1x error: `where { 	// Initialize context and teardown channel. }` locates 2 lines of tea.go@v1
- 1x error: `with` has a bad value in braces
- 1x error: `where { for f in flat_dependant.body_params }` locates 4 lines of fastapi/dependencies/utils.py@v1
- 1x error: the pattern has no match in fastapi/dependencies/utils.py
- 1x error: file .github/pr-push.yml does not exist
- 1x docs/en/docs/tutorial/query-params-str-validations.md@v1  220..232 (13/450 lines)
- 1x error: `lines N..N` needs a version
- 1x error: the pattern has 5 matches, not 4
- 1x error: the replacement uses a group that the pattern does not define
- 1x error: file .github/pr-submit.yml does not exist
- 1x error: the value of `last` ends with a space or a tab
- 1x error: the pattern has 4 matches, not 2
- 1x error: the value of `with` ends with a space or a tab
- 1x error: `where { app.use('/etag/*', etag()) }` locates 16 lines of src/middleware/etag/index.test.ts@v1
- 1x error: file src/middleware/etag/digest.test.ts does not exist
- 1x error: `where { it('Should parse signed cookies and return "false" for invalid signature' }` locates no line of src/util
- 1x error: `where { return "false" for wrong signature }` locates 2 lines of src/utils/cookie.test.ts@v1
- 1x error: `where { _per_directory_history_directory="$HISTORY_BASE${PWD:A}/history" }` locates 2 lines of plugins/per-direc
- 1x error: the pattern has 9 matches, not 8
- 1x error: `with {` has no closing `}`
- 1x error: `last {` has no value
- 1x error: the value of `find` ends with a space or a tab
- 1x error: the pattern has no match in okhttp/src/jvmTest/kotlin/okhttp3/EchOnFakeNetworkTest.kt
- 1x error: `where { @Test }` locates 9 lines of okhttp/src/jvmTest/kotlin/okhttp3/EchOnFakeNetworkTest.kt@v8
- 1x error: sub changes nothing in okhttp/src/jvmTest/kotlin/okhttp3/EchOnFakeNetworkTest.kt
- 1x error: a line of the value of `with` has too little indent
- 1x error: `where { def minibatch(tokens:Tensor): }` locates 2 lines of examples/mlperf/model_train.py@v1
- 1x error: the pattern has no match in test/opt/test_tensor_cores.py
- 1x error: the value of `first` ends with a space or a tab
- 1x error: the text of `first` is empty

## Failures

- fastapi-b5e1562a1e: wrong_result: Exit code 3 error: a value of one line has no block --> program:6 | 6 | with { | ^^^^^^ help: write with { CAN_PUSH: ${{ github.event.pull_request.head.repo.ful
- fastapi-5cd0678fb6: wrong_result: error: the replacement uses a group that the pattern does not define --> program:35 | 35 | with { ${{ steps.pr-submit.outputs.token }} } | ^^^^^^^^^^^^^^^^^^^^^
- hono-7195c24860: wrong_result: Exit code 2 error: `where { app.use('/etag/*', etag()) }` locates 16 lines of src/middleware/etag/index.test.ts@v1 --> program:29 | 29 | where { app.use('/etag/
