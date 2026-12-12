# Mode A trial summary

- tasks: 20
- final pass: 85% (17/20)
- first-try pass (pass and first exec ok): 40% (8/20)
- pass with no reject: 20% (4/20)
- cost total: USD 1.22
- duration total: 582s
- exec calls: 57, rejects: 25, help calls: 20, tool calls: 125, denied: 16
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 50% (1/2) | 0.05 |
| bubbletea | 2 | 50% (1/2) | 0% (0/2) | 0.06 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.11 |
| ghostty | 1 | 100% (1/1) | 0% (0/1) | 0.14 |
| gleam | 2 | 100% (2/2) | 0% (0/2) | 0.07 |
| hono | 2 | 50% (1/2) | 50% (1/2) | 0.13 |
| ohmyzsh | 1 | 100% (1/1) | 100% (1/1) | 0.08 |
| okhttp | 2 | 50% (1/2) | 50% (1/2) | 0.12 |
| phoenix | 1 | 100% (1/1) | 0% (0/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 50% (1/2) | 0.20 |
| tinygrad | 2 | 100% (2/2) | 50% (1/2) | 0.16 |
| tmux | 2 | 100% (2/2) | 100% (2/2) | 0.08 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 100% (2/2) | 0.08 |
| .eex | 1 | 100% (1/1) | 0% (0/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .json | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .kt | 2 | 50% (1/2) | 50% (1/2) | 0.12 |
| .md | 2 | 100% (2/2) | 50% (1/2) | 0.05 |
| .py | 5 | 100% (5/5) | 40% (2/5) | 0.47 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .ts | 2 | 50% (1/2) | 50% (1/2) | 0.13 |
| .yml | 1 | 0% (0/1) | 0% (0/1) | 0.03 |
| .zig | 1 | 100% (1/1) | 0% (0/1) | 0.14 |
| .zsh | 1 | 100% (1/1) | 100% (1/1) | 0.08 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.02 |

## Rejects by error text

- 4x error: `lines N..N` needs a version
- 2x error: the value of `last` has braces that do not match
- 2x error: the value of `where` has braces that do not match
- 2x error: a line of the value of `with` has too little indent
- 2x error: a value of one line has no block
- 1x error: `where { p.cancel() }` locates 3 lines of tea.go@v1
- 1x error: expected `target`
- 1x docs/v2.md@v1  60..69 (10/69 lines)
- 1x error: the value of `last` ends with a space or a tab
- 1x error: `where { for f in flat_dependant.body_params }` locates 4 lines of fastapi/dependencies/utils.py@v1
- 1x error: `first` has a bad value in braces
- 1x error: `last` has a bad value in braces
- 1x error: `last { } }` is not in line 75 of src/terminal/tmux/control.zig@v1
- 1x error: `with` has a bad value in braces
- 1x error: `file` has a bad value in braces
- 1x error: the value of `with` ends with a space or a tab
- 1x error: expected `first`
- 1x REVERTED tx#1

## Failures

- bubbletea-351d2159f8: tool_denied: different .github/dependabot.yml
- hono-241ae4c72b: tool_denied: different src/helper/cookie/index.test.ts
- okhttp-30aa589761: wrong_result: Exit code 3 error: the value of `where` has braces that do not match --> program:19 | 19 | where { when { } | ^^^^^^^^^^^^^^^^ note: tx read "when {" as the tex
