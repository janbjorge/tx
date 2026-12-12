# Mode A trial summary

- tasks: 20
- final pass: 95% (19/20)
- first-try pass (pass and first exec ok): 30% (6/20)
- pass with no reject: 25% (5/20)
- cost total: USD 1.60
- duration total: 691s
- exec calls: 79, rejects: 49, help calls: 20, tool calls: 151, denied: 15
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 100% (2/2) | 0.05 |
| bubbletea | 2 | 100% (2/2) | 50% (1/2) | 0.07 |
| fastapi | 1 | 100% (1/1) | 0% (0/1) | 0.16 |
| ghostty | 1 | 100% (1/1) | 0% (0/1) | 0.14 |
| gleam | 2 | 100% (2/2) | 0% (0/2) | 0.10 |
| hono | 2 | 100% (2/2) | 50% (1/2) | 0.20 |
| ohmyzsh | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| okhttp | 2 | 100% (2/2) | 50% (1/2) | 0.28 |
| phoenix | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| pydantic | 2 | 100% (2/2) | 0% (0/2) | 0.18 |
| tinygrad | 2 | 50% (1/2) | 0% (0/2) | 0.22 |
| tmux | 2 | 100% (2/2) | 0% (0/2) | 0.13 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .c | 2 | 100% (2/2) | 0% (0/2) | 0.13 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .go | 1 | 100% (1/1) | 0% (0/1) | 0.03 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 2 | 100% (2/2) | 50% (1/2) | 0.28 |
| .md | 2 | 100% (2/2) | 50% (1/2) | 0.05 |
| .py | 5 | 80% (4/5) | 0% (0/5) | 0.56 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| .ts | 2 | 100% (2/2) | 50% (1/2) | 0.20 |
| .yml | 1 | 100% (1/1) | 100% (1/1) | 0.04 |
| .zig | 1 | 100% (1/1) | 0% (0/1) | 0.14 |
| .zsh | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| CODEOWNERS | 1 | 100% (1/1) | 100% (1/1) | 0.02 |

## Rejects by error text

- 7x error: expected `first`
- 4x error: the value of `where` has braces that do not match
- 4x error: `last` has a bad value in braces
- 4x error: a line of the value of `with` has too little indent
- 3x error: `first` has a bad value in braces
- 3x error: `lines N..N` needs a version
- 2x error: a value of one line has no block
- 2x error: `with {` has no value
- 1x error: `where { p.cancel() }` locates 3 lines of tea.go@v1
- 1x error: the layout is not canonical
- 1x error: the value of `last` has braces that do not match
- 1x error: `last { pascal_case.push(char); }` is not in line 114 of compiler-core/src/strings.rs@v1
- 1x error: `last { pascal_case.push(char); }` is not in line 113 of compiler-core/src/strings.rs@v1
- 1x error: the value of `first` has braces that do not match
- 1x error: `last { switch (self.state) }` is not in line 75 of src/terminal/tmux/control.zig@v1
- 1x error: delete statement has no `last` field
- 1x error: the pattern has 6 matches, not 5
- 1x error: the pattern has 7 matches, not 5
- 1x error: a version is valid only with `lines N..N`
- 1x error: the pattern has 4 matches, not 2
- 1x error: `where` has a bad value in braces
- 1x error: the value of `place` ends with " }"
- 1x error: `place` takes one line
- 1x error: the pattern has no match in utf8-combined.c
- 1x REVERTED tx#1
- 1x error: `first {` has no value
- 1x REVERTED tx#2
- 1x error: CONFLICT okhttp/src/commonJvmAndroid/kotlin/okhttp3/CertificatePinner.kt@v5 (tx#2 bench): overlapping edit at 293

## Failures

- tinygrad-3cb786f447: tool_denied: error: `where` has a bad value in braces --> program:4 | 4 | where { with patch.object(Transformer, '__call__', return_value=Tensor([[42]])): | ^^^^^^^^^^^^^^^^
