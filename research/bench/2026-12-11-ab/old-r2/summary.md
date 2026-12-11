# Mode A trial summary

- tasks: 20
- final pass: 80% (16/20)
- first-try pass (pass and first exec ok): 50% (10/20)
- pass with no reject: 40% (8/20)
- cost total: USD 1.59
- duration total: 655s
- exec calls: 76, rejects: 21, help calls: 20, tool calls: 145, denied: 17
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.04 |
| bubbletea | 2 | 100% (2/2) | 0% (0/2) | 0.08 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.26 |
| ghostty | 1 | 100% (1/1) | 0% (0/1) | 0.11 |
| gleam | 2 | 100% (2/2) | 50% (1/2) | 0.11 |
| hono | 2 | 0% (0/2) | 0% (0/2) | 0.16 |
| ohmyzsh | 1 | 0% (0/1) | 0% (0/1) | 0.08 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.25 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| pydantic | 2 | 50% (1/2) | 50% (1/2) | 0.11 |
| tinygrad | 2 | 100% (2/2) | 100% (2/2) | 0.22 |
| tmux | 2 | 100% (2/2) | 100% (2/2) | 0.14 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 100% (2/2) | 0.14 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.25 |
| .md | 2 | 100% (2/2) | 100% (2/2) | 0.06 |
| .py | 5 | 80% (4/5) | 60% (3/5) | 0.59 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.08 |
| .ts | 2 | 0% (0/2) | 0% (0/2) | 0.16 |
| .yml | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .zig | 1 | 100% (1/1) | 0% (0/1) | 0.11 |
| .zsh | 1 | 0% (0/1) | 0% (0/1) | 0.08 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.02 |

## Rejects by error text

- 6x error: a value with braces goes in a block
- 4x error: `lines N..N` needs a version
- 3x error: a value of one line has no block
- 2x error: `last` has a bad value in braces
- 1x error: `first` has a bad value in braces
- 1x error: CONFLICT fastapi/dependencies/utils.py@v15 (tx#1 bench): overlapping edit at 1069..1080 conflicts with 1069..1080
- 1x error: the replacement uses a group that the pattern does not define
- 1x error: expected `before TARGET`, `after TARGET`, `before first line` or `after last line`
- 1x error: a line of the value of `with` has too little indent
- 1x error: `place` takes one line

## Failures

- hono-241ae4c72b: tool_denied: different src/helper/cookie/index.test.ts
- ohmyzsh-fab613bd93: tool_denied: different lib/termsupport.zsh
- hono-28e8572cd2: tool_denied: different src/adapter/aws-lambda/handler.test.ts
- pydantic-7d5a754994: tool_denied: different tests/test_datetime.py
