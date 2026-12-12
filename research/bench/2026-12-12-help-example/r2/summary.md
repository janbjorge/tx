# Mode A trial summary

- tasks: 20
- final pass: 90% (18/20)
- first-try pass (pass and first exec ok): 65% (13/20)
- pass with no reject: 60% (12/20)
- cost total: USD 1.27
- duration total: 514s
- exec calls: 59, rejects: 13, help calls: 20, tool calls: 120, denied: 11
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.06 |
| bubbletea | 2 | 100% (2/2) | 50% (1/2) | 0.07 |
| fastapi | 1 | 100% (1/1) | 100% (1/1) | 0.13 |
| ghostty | 1 | 100% (1/1) | 0% (0/1) | 0.12 |
| gleam | 2 | 100% (2/2) | 50% (1/2) | 0.07 |
| hono | 2 | 50% (1/2) | 0% (0/2) | 0.11 |
| ohmyzsh | 1 | 0% (0/1) | 0% (0/1) | 0.08 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.18 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 100% (2/2) | 0.20 |
| tinygrad | 2 | 100% (2/2) | 100% (2/2) | 0.15 |
| tmux | 2 | 100% (2/2) | 100% (2/2) | 0.07 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 100% (2/2) | 0.07 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.18 |
| .md | 2 | 100% (2/2) | 100% (2/2) | 0.06 |
| .py | 5 | 100% (5/5) | 100% (5/5) | 0.48 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .ts | 2 | 50% (1/2) | 0% (0/2) | 0.11 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| .zig | 1 | 100% (1/1) | 0% (0/1) | 0.12 |
| .zsh | 1 | 0% (0/1) | 0% (0/1) | 0.08 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.03 |

## Rejects by error text

- 2x error: a version is valid only with `lines N..N`
- 2x error: `first` has a bad value in braces
- 2x error: the value of `last` has braces that do not match
- 1x error: expected `target`
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: the value of `where` has braces that do not match
- 1x error: `first {` has no value
- 1x error: the text of `first` is empty
- 1x error: `where { flat_dependant, }` locates 4 lines of fastapi/routing.py@v1
- 1x error: `with {` has no closing `}`

## Failures

- hono-28e8572cd2: tool_denied: different src/adapter/aws-lambda/handler.test.ts
- ohmyzsh-fab613bd93: tool_denied: different lib/termsupport.zsh
