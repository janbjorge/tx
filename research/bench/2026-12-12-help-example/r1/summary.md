# Mode A trial summary

- tasks: 20
- final pass: 90% (18/20)
- first-try pass (pass and first exec ok): 60% (12/20)
- pass with no reject: 55% (11/20)
- cost total: USD 1.23
- duration total: 429s
- exec calls: 45, rejects: 10, help calls: 20, tool calls: 110, denied: 12
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.07 |
| bubbletea | 2 | 100% (2/2) | 100% (2/2) | 0.09 |
| fastapi | 1 | 0% (0/1) | 0% (0/1) | 0.10 |
| ghostty | 1 | 100% (1/1) | 0% (0/1) | 0.09 |
| gleam | 2 | 100% (2/2) | 50% (1/2) | 0.08 |
| hono | 2 | 50% (1/2) | 0% (0/2) | 0.15 |
| ohmyzsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.17 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| pydantic | 2 | 100% (2/2) | 50% (1/2) | 0.18 |
| tinygrad | 2 | 100% (2/2) | 50% (1/2) | 0.15 |
| tmux | 2 | 100% (2/2) | 100% (2/2) | 0.09 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 100% (2/2) | 0.09 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .go | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.17 |
| .md | 2 | 100% (2/2) | 100% (2/2) | 0.07 |
| .py | 5 | 80% (4/5) | 40% (2/5) | 0.43 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .ts | 2 | 50% (1/2) | 0% (0/2) | 0.15 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.05 |
| .zig | 1 | 100% (1/1) | 0% (0/1) | 0.09 |
| .zsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.03 |

## Rejects by error text

- 2x error: `where` has a bad value in braces
- 2x error: the value of `last` has braces that do not match
- 1x error: `first` has a bad value in braces
- 1x error: the pattern has 4 matches, not 2
- 1x error: a value of one line has no block
- 1x REVERTED tx#2
- 1x error: the value of `place` ends with " }"
- 1x error: `with` has a bad value in braces

## Failures

- fastapi-23e4a10434: wrong_result: different fastapi/routing.py
- hono-28e8572cd2: tool_denied: Exit code 2 error: the pattern has 4 matches, not 2 --> program:6 | 6 | expect { 2 } | ^ found 4 in src/adapter/aws-lambda/handler.ts note: the lines with a mat
