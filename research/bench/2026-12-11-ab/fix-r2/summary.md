# Mode A trial summary

- tasks: 20
- final pass: 90% (18/20)
- first-try pass (pass and first exec ok): 35% (7/20)
- pass with no reject: 25% (5/20)
- cost total: USD 1.40
- duration total: 652s
- exec calls: 69, rejects: 30, help calls: 20, tool calls: 149, denied: 21
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 50% (1/2) | 0.05 |
| bubbletea | 2 | 100% (2/2) | 50% (1/2) | 0.06 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.12 |
| ghostty | 1 | 100% (1/1) | 0% (0/1) | 0.13 |
| gleam | 2 | 100% (2/2) | 0% (0/2) | 0.08 |
| hono | 2 | 50% (1/2) | 50% (1/2) | 0.14 |
| ohmyzsh | 1 | 0% (0/1) | 0% (0/1) | 0.07 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.22 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 50% (1/2) | 0.16 |
| tinygrad | 2 | 100% (2/2) | 50% (1/2) | 0.21 |
| tmux | 2 | 100% (2/2) | 0% (0/2) | 0.14 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 0% (0/2) | 0.14 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.22 |
| .md | 2 | 100% (2/2) | 0% (0/2) | 0.06 |
| .py | 5 | 100% (5/5) | 40% (2/5) | 0.49 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .ts | 2 | 50% (1/2) | 50% (1/2) | 0.14 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| .zig | 1 | 100% (1/1) | 0% (0/1) | 0.13 |
| .zsh | 1 | 0% (0/1) | 0% (0/1) | 0.07 |
| CODEOWNERS | 1 | 100% (1/1) | 0% (0/1) | 0.03 |

## Rejects by error text

- 3x error: the value of `last` has braces that do not match
- 3x error: `lines N..N` needs a version
- 3x error: a line of the value of `with` has too little indent
- 3x error: `first` has a bad value in braces
- 2x error: `where` has a bad value in braces
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: `target` is not a field of a insert statement
- 1x error: the layout is not canonical
- 1x error: the number in `expect` must be a whole number above 0
- 1x error: the pattern has 4 matches, not 2
- 1x error: `last` has a bad value in braces
- 1x REVERTED tx#2
- 1x error: CONFLICT test/unit/test_llm_server.py@v7: requested version v8 is newer than current v7
- 1x error: the value of `place` ends with " }"
- 1x error: the pattern has no match in utf8-combined.c
- 1x error: the value of `first` has braces that do not match
- 1x error: `with {` has no value
- 1x error: the value of `find` ends with a space or a tab
- 1x error: the value of `with` ends with a space or a tab
- 1x REVERTED tx#1
- 1x error: the value of `place` has braces that do not match

## Failures

- hono-28e8572cd2: tool_denied: error: the pattern has 4 matches, not 2 --> program:6 | 6 | expect { 2 } | ^ found 4 in src/adapter/aws-lambda/handler.ts note: the lines with a match src/adapt
- ohmyzsh-fab613bd93: tool_denied: different lib/termsupport.zsh
