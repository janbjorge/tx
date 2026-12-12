# Mode A trial summary

- tasks: 20
- final pass: 90% (18/20)
- first-try pass (pass and first exec ok): 45% (9/20)
- pass with no reject: 25% (5/20)
- cost total: USD 1.35
- duration total: 593s
- exec calls: 73, rejects: 36, help calls: 20, tool calls: 139, denied: 15
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.05 |
| bubbletea | 2 | 100% (2/2) | 50% (1/2) | 0.07 |
| fastapi | 1 | 100% (1/1) | 100% (1/1) | 0.16 |
| ghostty | 1 | 0% (0/1) | 0% (0/1) | 0.04 |
| gleam | 2 | 100% (2/2) | 0% (0/2) | 0.09 |
| hono | 2 | 50% (1/2) | 0% (0/2) | 0.14 |
| ohmyzsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.17 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 0% (0/2) | 0.22 |
| tinygrad | 2 | 100% (2/2) | 100% (2/2) | 0.25 |
| tmux | 2 | 100% (2/2) | 0% (0/2) | 0.10 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 0% (0/2) | 0.10 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.17 |
| .md | 2 | 100% (2/2) | 50% (1/2) | 0.05 |
| .py | 5 | 100% (5/5) | 60% (3/5) | 0.63 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.06 |
| .ts | 2 | 50% (1/2) | 0% (0/2) | 0.14 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| .zig | 1 | 0% (0/1) | 0% (0/1) | 0.04 |
| .zsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.02 |

## Rejects by error text

- 7x error: expected `first`
- 5x error: `lines N..N` needs a version
- 4x error: a line of the value of `with` has too little indent
- 2x error: expected `target`
- 2x error: the value of `first` has braces that do not match
- 1x error: the layout is not canonical
- 1x error: `last` has a bad value in braces
- 1x error: the pattern has 4 matches, not 2
- 1x REVERTED tx#1
- 1x error: CONFLICT fastapi/routing.py@v2: requested version v3 is newer than current v2
- 1x error: delete statement has no `first` field
- 1x error: the value of `find` has braces that do not match
- 1x REVERTED tx#5
- 1x error: `place` takes one line
- 1x error: the pattern has 5 matches, not 10
- 1x OK tx#2 line 1: sub 5 substitutions in pydantic/networks.py@v3
- 1x error: `from` has a bad value in braces
- 1x error: the value of `find` ends with a space or a tab
- 1x error: CONFLICT test/unit/test_llm_server.py@v6: requested version v7 is newer than current v6
- 1x error: the value of `place` ends with " }"
- 1x error: a value of one line has no block

## Failures

- ghostty-e8b858cc66: tool_denied: different src/terminal/tmux/control.zig
- hono-241ae4c72b: tool_denied: different src/helper/cookie/index.test.ts
