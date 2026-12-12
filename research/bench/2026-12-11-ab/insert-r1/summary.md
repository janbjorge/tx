# Mode A trial summary

- tasks: 20
- final pass: 80% (16/20)
- first-try pass (pass and first exec ok): 40% (8/20)
- pass with no reject: 40% (8/20)
- cost total: USD 1.13
- duration total: 428s
- exec calls: 39, rejects: 21, help calls: 20, tool calls: 96, denied: 9
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.06 |
| bubbletea | 2 | 100% (2/2) | 50% (1/2) | 0.09 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.15 |
| ghostty | 1 | 0% (0/1) | 0% (0/1) | 0.05 |
| gleam | 2 | 100% (2/2) | 50% (1/2) | 0.09 |
| hono | 2 | 0% (0/2) | 0% (0/2) | 0.08 |
| ohmyzsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.16 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 50% (1/2) | 0.15 |
| tinygrad | 2 | 50% (1/2) | 0% (0/2) | 0.13 |
| tmux | 2 | 100% (2/2) | 0% (0/2) | 0.11 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 0% (0/2) | 0.11 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.16 |
| .md | 2 | 100% (2/2) | 100% (2/2) | 0.07 |
| .py | 5 | 80% (4/5) | 20% (1/5) | 0.43 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .ts | 2 | 0% (0/2) | 0% (0/2) | 0.08 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.05 |
| .zig | 1 | 0% (0/1) | 0% (0/1) | 0.05 |
| .zsh | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.03 |

## Rejects by error text

- 2x error: the value of `last` has braces that do not match
- 2x error: expected `first`
- 2x error: a value of one line has no block
- 1x error: `where { 	p.cancel() }` locates 2 lines of tea.go@v1
- 1x error: `last { ^ }` is not in line 114 of compiler-core/src/strings.rs@v1
- 1x error: `last { get_dependant, }` is not in line 62 of fastapi/routing.py@v1
- 1x error: `where { flat_dependant, }` locates 4 lines of fastapi/routing.py@v1
- 1x error: `where` has a bad value in braces
- 1x error: the value of `first` has braces that do not match
- 1x error: the value of `find` has braces that do not match
- 1x error: `with {` has no value
- 1x error: `lines N..N` needs a version
- 1x REVERTED tx#1
- 1x error: CONFLICT pydantic/networks.py@v3 (tx#1 bench): concurrent insertion at line 1383 overlaps 1382..1383
- 1x error: expected `target`
- 1x error: `where { @Context(ALLOW_TF32=1) }` locates 13 lines of test/opt/test_tensor_cores.py@v1
- 1x error: `first` has a bad value in braces
- 1x error: the pattern has no match in utf8-combined.c

## Failures

- ghostty-e8b858cc66: tool_denied: different src/terminal/tmux/control.zig
- hono-28e8572cd2: tool_denied: different src/adapter/aws-lambda/handler.test.ts
- hono-241ae4c72b: tool_denied: different src/helper/cookie/index.test.ts
- tinygrad-3cb786f447: tool_denied: different test/unit/test_llm_server.py
