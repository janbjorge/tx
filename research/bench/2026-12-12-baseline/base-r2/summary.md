# Mode A trial summary

- tasks: 42
- final pass: 95% (40/42)
- first-try pass (pass and first exec ok): 64% (27/42)
- pass with no reject: 57% (24/42)
- cost total: USD 2.94
- duration total: 1056s
- exec calls: 139, rejects: 32, help calls: 42, tool calls: 255, denied: 7
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 50% (1/2) | 0.06 |
| bubbletea | 3 | 100% (3/3) | 33% (1/3) | 0.16 |
| docker-python | 1 | 100% (1/1) | 100% (1/1) | 0.18 |
| fastapi | 5 | 80% (4/5) | 60% (3/5) | 0.48 |
| ghostty | 3 | 100% (3/3) | 100% (3/3) | 0.18 |
| gleam | 3 | 100% (3/3) | 67% (2/3) | 0.10 |
| hono | 5 | 80% (4/5) | 60% (3/5) | 0.36 |
| ohmyzsh | 2 | 100% (2/2) | 50% (1/2) | 0.10 |
| okhttp | 4 | 100% (4/4) | 50% (2/4) | 0.37 |
| phoenix | 3 | 100% (3/3) | 100% (3/3) | 0.14 |
| pydantic | 3 | 100% (3/3) | 33% (1/3) | 0.35 |
| tinygrad | 3 | 100% (3/3) | 33% (1/3) | 0.21 |
| tmux | 5 | 100% (5/5) | 100% (5/5) | 0.24 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .1 | 1 | 100% (1/1) | 100% (1/1) | 0.07 |
| .api | 1 | 100% (1/1) | 100% (1/1) | 0.11 |
| .c | 5 | 100% (5/5) | 100% (5/5) | 0.24 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .ex | 1 | 100% (1/1) | 100% (1/1) | 0.09 |
| .exs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .go | 2 | 100% (2/2) | 0% (0/2) | 0.13 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .kt | 4 | 100% (4/4) | 50% (2/4) | 0.37 |
| .md | 3 | 100% (3/3) | 67% (2/3) | 0.14 |
| .mjs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .py | 9 | 100% (9/9) | 56% (5/9) | 0.76 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .template | 1 | 100% (1/1) | 100% (1/1) | 0.18 |
| .ts | 5 | 80% (4/5) | 60% (3/5) | 0.36 |
| .yml | 3 | 67% (2/3) | 33% (1/3) | 0.31 |
| .zig | 3 | 100% (3/3) | 100% (3/3) | 0.18 |
| .zsh | 2 | 100% (2/2) | 50% (1/2) | 0.10 |
| CODEOWNERS | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| Dockerfile | 1 | 100% (1/1) | 100% (1/1) | 0.18 |

## Rejects by error text

- 4x error: expected `first`
- 3x error: a value of one line has no block
- 3x error: the value of `place` ends with " }"
- 2x error: a version is valid only with `lines N..N`
- 2x error: the value of `where` has braces that do not match
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: `find` has a bad value in braces
- 1x error: `where { runs-on: ubuntu-latest }` locates 2 lines of .github/workflows/pre-commit.yml@v1
- 1x error: `where { if: env.CAN_PUSH == 'true' }` locates 3 lines of .github/workflows/pre-commit.yml@v9
- 1x error: file .github/pr-push.yml does not exist
- 1x error: the replacement uses a group that the pattern does not define
- 1x error: file src/middleware/etag/digest.test.ts does not exist
- 1x REVERTED tx#2
- 1x src/helper/proxy/index.ts@v4  184..188 (5/201 lines)
- 1x error: `where { _per_directory_history_directory="$HISTORY_BASE${PWD:A}/history" }` locates 2 lines of plugins/per-direc
- 1x error: the value of `last` has braces that do not match
- 1x error: `with {` has no value
- 1x error: an empty value goes in a block
- 1x error: the value of `first` has braces that do not match
- 1x error: a line of the value of `with` has too little indent
- 1x error: the layout is not canonical
- 1x error: `last` has a bad value in braces
- 1x error: expected `before TARGET`, `after TARGET`, `before first line` or `after last line`

## Failures

- fastapi-b5e1562a1e: wrong_result: Exit code 3 error: a value of one line has no block --> program:6 | 6 | with { | ^^^^^^ help: write with { CAN_PUSH: ${{ github.event.pull_request.head.repo.ful
- hono-7195c24860: wrong_result: Exit code 3 error: file src/middleware/etag/digest.test.ts does not exist --> program:2 | 2 | file { src/middleware/etag/digest.test.ts } | ^^^^^^^^^^^^^^^^^^^^
