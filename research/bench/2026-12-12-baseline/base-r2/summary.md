# Mode A trial summary

- tasks: 42
- final pass: 95% (40/42)
- first-try pass (pass and first exec ok): 29% (12/42)
- pass with no reject: 26% (11/42)
- cost total: USD 2.94
- duration total: 1056s
- exec calls: 139, rejects: 77, help calls: 42, tool calls: 255, denied: 7
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 50% (1/2) | 0.06 |
| bubbletea | 3 | 100% (3/3) | 33% (1/3) | 0.16 |
| docker-python | 1 | 100% (1/1) | 0% (0/1) | 0.18 |
| fastapi | 5 | 80% (4/5) | 20% (1/5) | 0.48 |
| ghostty | 3 | 100% (3/3) | 33% (1/3) | 0.18 |
| gleam | 3 | 100% (3/3) | 33% (1/3) | 0.10 |
| hono | 5 | 80% (4/5) | 0% (0/5) | 0.36 |
| ohmyzsh | 2 | 100% (2/2) | 50% (1/2) | 0.10 |
| okhttp | 4 | 100% (4/4) | 25% (1/4) | 0.37 |
| phoenix | 3 | 100% (3/3) | 67% (2/3) | 0.14 |
| pydantic | 3 | 100% (3/3) | 33% (1/3) | 0.35 |
| tinygrad | 3 | 100% (3/3) | 33% (1/3) | 0.21 |
| tmux | 5 | 100% (5/5) | 20% (1/5) | 0.24 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .1 | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| .api | 1 | 100% (1/1) | 0% (0/1) | 0.11 |
| .c | 5 | 100% (5/5) | 20% (1/5) | 0.24 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .ex | 1 | 100% (1/1) | 0% (0/1) | 0.09 |
| .exs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .go | 2 | 100% (2/2) | 0% (0/2) | 0.13 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .kt | 4 | 100% (4/4) | 25% (1/4) | 0.37 |
| .md | 3 | 100% (3/3) | 0% (0/3) | 0.14 |
| .mjs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .py | 9 | 100% (9/9) | 33% (3/9) | 0.76 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .template | 1 | 100% (1/1) | 0% (0/1) | 0.18 |
| .ts | 5 | 80% (4/5) | 0% (0/5) | 0.36 |
| .yml | 3 | 67% (2/3) | 33% (1/3) | 0.31 |
| .zig | 3 | 100% (3/3) | 33% (1/3) | 0.18 |
| .zsh | 2 | 100% (2/2) | 50% (1/2) | 0.10 |
| CODEOWNERS | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| Dockerfile | 1 | 100% (1/1) | 0% (0/1) | 0.18 |

## Rejects by error text

- 7x error: a value of one line has no block
- 5x error: a version is valid only with `lines N..N`
- 5x error: the value of `where` has braces that do not match
- 5x error: expected `first`
- 4x error: the value of `last` has braces that do not match
- 4x error: the value of `place` ends with " }"
- 3x error: `with {` has no value
- 3x error: `lines N..N` needs a version
- 2x error: `last` has a bad value in braces
- 2x error: `last {` has no value
- 2x error: `first` has a bad value in braces
- 2x error: the layout is not canonical
- 2x REVERTED tx#2
- 2x error: the value of `first` has braces that do not match
- 2x error: `with` has a bad value in braces
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: `find` has a bad value in braces
- 1x error: `where { // Initialize context and teardown channel. }` locates 2 lines of tea.go@v1
- 1x error: the pattern has 8 matches, not 4
- 1x error: `where { runs-on: ubuntu-latest }` locates 2 lines of .github/workflows/pre-commit.yml@v1
- 1x error: `where { if: env.CAN_PUSH == 'true' }` locates 3 lines of .github/workflows/pre-commit.yml@v9
- 1x error: file .github/pr-push.yml does not exist
- 1x REVERTED tx#1
- 1x error: the text of `last` is empty
- 1x error: `first {` has no value
- 1x error: `where { {{ ) else "" end -}} }` locates 5 lines of Dockerfile-windows.template@v7
- 1x error: the replacement uses a group that the pattern does not define
- 1x error: the pattern has 4 matches, not 2
- 1x error: file src/middleware/etag/digest.test.ts does not exist
- 1x error: `where { hopByHopHeaders.forEach((header) => }` locates 2 lines of src/helper/proxy/index.ts@v2
- 1x src/helper/proxy/index.ts@v4  184..188 (5/201 lines)
- 1x error: the value of `first` ends with a space or a tab
- 1x error: `where { _per_directory_history_directory="$HISTORY_BASE${PWD:A}/history" }` locates 2 lines of plugins/per-direc
- 1x error: file src/main/kotlin/okhttp3/dnsoverhttps/DnsOverHttps.kt does not exist
- 1x error: the pattern has 12 matches, not 11
- 1x error: an empty value goes in a block
- 1x error: the text of `first` is empty
- 1x error: the value of `until` has braces that do not match
- 1x error: a line of the value of `with` has too little indent
- 1x error: `where { def _display(self) -> str: }` locates 2 lines of pydantic/types.py@v1
- 1x error: `where { 					sc->reversed = 0; }` locates 8 lines of format.c@v1
- 1x error: expected `before TARGET`, `after TARGET`, `before first line` or `after last line`

## Failures

- fastapi-b5e1562a1e: wrong_result: Exit code 3 error: a value of one line has no block --> program:6 | 6 | with { | ^^^^^^ help: write with { CAN_PUSH: ${{ github.event.pull_request.head.repo.ful
- hono-7195c24860: wrong_result: error: `lines N..N` needs a version --> program:26 | 26 | file { src/middleware/etag/index.test.ts } | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ no version note: an edi
