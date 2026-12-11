# Mode A trial summary

- tasks: 20
- final pass: 95% (19/20)
- first-try pass (pass and first exec ok): 65% (13/20)
- pass with no reject: 45% (9/20)
- cost total: USD 1.56
- duration total: 713s
- exec calls: 78, rejects: 24, help calls: 20, tool calls: 164, denied: 21
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.06 |
| bubbletea | 2 | 100% (2/2) | 50% (1/2) | 0.08 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.12 |
| ghostty | 1 | 0% (0/1) | 0% (0/1) | 0.13 |
| gleam | 2 | 100% (2/2) | 50% (1/2) | 0.08 |
| hono | 2 | 100% (2/2) | 50% (1/2) | 0.23 |
| ohmyzsh | 1 | 100% (1/1) | 100% (1/1) | 0.11 |
| okhttp | 2 | 100% (2/2) | 100% (2/2) | 0.17 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 50% (1/2) | 0.24 |
| tinygrad | 2 | 100% (2/2) | 50% (1/2) | 0.18 |
| tmux | 2 | 100% (2/2) | 100% (2/2) | 0.11 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 100% (2/2) | 0.11 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .kt | 2 | 100% (2/2) | 100% (2/2) | 0.17 |
| .md | 2 | 100% (2/2) | 100% (2/2) | 0.06 |
| .py | 5 | 100% (5/5) | 40% (2/5) | 0.55 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .ts | 2 | 100% (2/2) | 50% (1/2) | 0.23 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| .zig | 1 | 0% (0/1) | 0% (0/1) | 0.13 |
| .zsh | 1 | 100% (1/1) | 100% (1/1) | 0.11 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.03 |

## Rejects by error text

- 9x error: `lines N..N` needs a version
- 5x error: the value of `last` has braces that do not match
- 2x error: a line of the value of `with` has too little indent
- 1x error: `first` has a bad value in braces
- 1x error: `last { } }` is not in line 75 of src/terminal/tmux/control.zig@v1
- 1x error: `last` has a bad value in braces
- 1x error: the pattern has 4 matches, not 2
- 1x error: the pattern has 33 matches, not 1
- 1x error: the number in `expect` must be a whole number above 0
- 1x OK tx#3 line 1: sub 3 substitutions in tests/test_datetime.py@v10
- 1x error: the value of `place` has braces that do not match

## Failures

- ghostty-e8b858cc66: tool_denied: Exit code 3 error: `first` has a bad value in braces --> program:4 | 4 | first { if (self.buffer.written().len >= self.max_bytes) { | ^^^^^^^^^^^^^^^^^^^^^^^^^^
