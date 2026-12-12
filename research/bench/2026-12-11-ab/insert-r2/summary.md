# Mode A trial summary

- tasks: 20
- final pass: 100% (20/20)
- first-try pass (pass and first exec ok): 40% (8/20)
- pass with no reject: 35% (7/20)
- cost total: USD 1.26
- duration total: 547s
- exec calls: 57, rejects: 29, help calls: 20, tool calls: 123, denied: 14
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.05 |
| bubbletea | 2 | 100% (2/2) | 0% (0/2) | 0.08 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.11 |
| ghostty | 1 | 100% (1/1) | 0% (0/1) | 0.10 |
| gleam | 2 | 100% (2/2) | 0% (0/2) | 0.11 |
| hono | 2 | 100% (2/2) | 50% (1/2) | 0.14 |
| ohmyzsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.14 |
| phoenix | 1 | 100% (1/1) | 0% (0/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 100% (2/2) | 0.10 |
| tinygrad | 2 | 100% (2/2) | 0% (0/2) | 0.26 |
| tmux | 2 | 100% (2/2) | 50% (1/2) | 0.11 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 50% (1/2) | 0.11 |
| .eex | 1 | 100% (1/1) | 0% (0/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.14 |
| .md | 2 | 100% (2/2) | 50% (1/2) | 0.05 |
| .py | 5 | 100% (5/5) | 40% (2/5) | 0.47 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.09 |
| .ts | 2 | 100% (2/2) | 50% (1/2) | 0.14 |
| .yml | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .zig | 1 | 100% (1/1) | 0% (0/1) | 0.10 |
| .zsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.02 |

## Rejects by error text

- 3x error: the layout is not canonical
- 2x error: the value of `where` has braces that do not match
- 2x error: the number in `expect` must be a whole number above 0
- 2x error: `lines N..N` needs a version
- 2x error: the value of `first` has braces that do not match
- 2x error: the value of `last` has braces that do not match
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: `first { x }` is not in line 1 of .github/dependabot.yml@v1
- 1x error: `last` has a bad value in braces
- 1x error: expected `first`
- 1x error: `file` has a bad value in braces
- 1x error: the pattern has 4 matches, not 2
- 1x error: `where` has a bad value in braces
- 1x error: a version is valid only with `lines N..N`
- 1x error: `with` has a bad value in braces
- 1x error: a value of one line has no block
- 1x error: a line of the value of `with` has too little indent
- 1x error: `where { to_program(ast, Device[Device.DEFAULT].renderer) }` locates 4 lines of test/opt/test_tensor_cores.py@v1
- 1x error: the value of `find` ends with a space or a tab
- 1x error: the pattern has no match in test/opt/test_tensor_cores.py
- 1x REVERTED tx#1
- 1x error: the value of `place` ends with " }"

## Failures

none
