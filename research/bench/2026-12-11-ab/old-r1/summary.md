# Mode A trial summary

- tasks: 20
- final pass: 95% (19/20)
- first-try pass (pass and first exec ok): 10% (2/20)
- pass with no reject: 10% (2/20)
- cost total: USD 1.52
- duration total: 627s
- exec calls: 73, rejects: 40, help calls: 20, tool calls: 150, denied: 16
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 50% (1/2) | 0.05 |
| bubbletea | 2 | 100% (2/2) | 50% (1/2) | 0.10 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.20 |
| ghostty | 1 | 0% (0/1) | 0% (0/1) | 0.04 |
| gleam | 2 | 100% (2/2) | 0% (0/2) | 0.13 |
| hono | 2 | 100% (2/2) | 0% (0/2) | 0.24 |
| ohmyzsh | 1 | 100% (1/1) | 0% (0/1) | 0.13 |
| okhttp | 2 | 100% (2/2) | 0% (0/2) | 0.14 |
| phoenix | 1 | 100% (1/1) | 0% (0/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 0% (0/2) | 0.15 |
| tinygrad | 2 | 100% (2/2) | 0% (0/2) | 0.17 |
| tmux | 2 | 100% (2/2) | 0% (0/2) | 0.16 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 0% (0/2) | 0.16 |
| .eex | 1 | 100% (1/1) | 0% (0/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .json | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .kt | 2 | 100% (2/2) | 0% (0/2) | 0.14 |
| .md | 2 | 100% (2/2) | 50% (1/2) | 0.06 |
| .py | 5 | 100% (5/5) | 0% (0/5) | 0.52 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.09 |
| .ts | 2 | 100% (2/2) | 0% (0/2) | 0.24 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.06 |
| .zig | 1 | 0% (0/1) | 0% (0/1) | 0.04 |
| .zsh | 1 | 100% (1/1) | 0% (0/1) | 0.13 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.02 |

## Rejects by error text

- 10x error: a line of the value of `with` has too little indent
- 5x error: a value with braces goes in a block
- 4x error: a value of one line has no block
- 3x error: `lines N..N` needs a version
- 2x error: `with` has a bad value in braces
- 2x error: the layout is not canonical
- 2x error: `last` has a bad value in braces
- 2x REVERTED tx#1
- 2x error: `with {` has no closing `}`
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: the pattern has 4 matches, not 2
- 1x error: CONFLICT src/adapter/aws-lambda/handler.ts@v5 (tx#1 bench): overlapping edit at 468..468 conflicts with 468..468
- 1x error: `target` is not a field of a insert statement
- 1x error: the pattern has 8 matches, not 6
- 1x error: `where { flat_dependant = get_flat_dependant(dependant) }` locates no line of fastapi/routing.py@v2
- 1x error: `file` has a bad value in braces
- 1x error: CONFLICT lib/termsupport.zsh@v9 (tx#1 bench): overlapping edit at 29..32 conflicts with 29..32

## Failures

- ghostty-e8b858cc66: tool_denied: different src/terminal/tmux/control.zig
