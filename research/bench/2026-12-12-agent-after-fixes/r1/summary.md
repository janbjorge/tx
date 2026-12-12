# Mode A trial summary

- tasks: 42
- final pass: 90% (38/42)
- first-try pass (pass and first exec ok): 48% (20/42)
- pass with no reject: 40% (17/42)
- cost total: USD 2.77
- duration total: 858s
- exec calls: 107, rejects: 51, help calls: 42, tool calls: 233, denied: 11
- isolation leaks: 0 task(s)

## By repo

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| argo-helm | 2 | 100% (2/2) | 50% (1/2) | 0.08 |
| bubbletea | 3 | 100% (3/3) | 33% (1/3) | 0.21 |
| docker-python | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| fastapi | 5 | 60% (3/5) | 20% (1/5) | 0.49 |
| ghostty | 3 | 100% (3/3) | 67% (2/3) | 0.18 |
| gleam | 3 | 100% (3/3) | 67% (2/3) | 0.11 |
| hono | 5 | 80% (4/5) | 60% (3/5) | 0.39 |
| ohmyzsh | 2 | 100% (2/2) | 100% (2/2) | 0.11 |
| okhttp | 4 | 100% (4/4) | 50% (2/4) | 0.31 |
| phoenix | 3 | 100% (3/3) | 67% (2/3) | 0.13 |
| pydantic | 3 | 67% (2/3) | 33% (1/3) | 0.23 |
| tinygrad | 3 | 100% (3/3) | 33% (1/3) | 0.22 |
| tmux | 5 | 100% (5/5) | 40% (2/5) | 0.26 |

## By file type

| key | n | pass | first-try | cost USD |
|---|---|---|---|---|
| .1 | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| .api | 1 | 100% (1/1) | 0% (0/1) | 0.10 |
| .c | 5 | 100% (5/5) | 40% (2/5) | 0.26 |
| .eex | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .ex | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| .exs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .go | 2 | 100% (2/2) | 0% (0/2) | 0.17 |
| .json | 1 | 100% (1/1) | 100% (1/1) | 0.02 |
| .kt | 4 | 100% (4/4) | 50% (2/4) | 0.31 |
| .md | 3 | 100% (3/3) | 67% (2/3) | 0.14 |
| .mjs | 1 | 100% (1/1) | 100% (1/1) | 0.03 |
| .py | 9 | 89% (8/9) | 33% (3/9) | 0.68 |
| .rs | 1 | 100% (1/1) | 0% (0/1) | 0.04 |
| .template | 1 | 100% (1/1) | 0% (0/1) | 0.07 |
| .ts | 5 | 80% (4/5) | 60% (3/5) | 0.39 |
| .yml | 3 | 33% (1/3) | 33% (1/3) | 0.30 |
| .zig | 3 | 100% (3/3) | 67% (2/3) | 0.18 |
| .zsh | 2 | 100% (2/2) | 100% (2/2) | 0.11 |
| CODEOWNERS | 1 | 100% (1/1) | 0% (0/1) | 0.05 |
| Dockerfile | 1 | 100% (1/1) | 0% (0/1) | 0.07 |

## Rejects by error text

- 6x error: a version is valid only with `lines N..N`
- 4x error: `last` has a bad value in braces
- 4x error: a value of one line has no block
- 3x error: expected `first`
- 3x error: expected `before TARGET`, `after TARGET`, `before first line` or `after last line`
- 2x error: `where` has a bad value in braces
- 2x error: a line of the value of `with` has too little indent
- 1x error: expected `target`
- 1x error: the pattern has no match in tea.go
- 1x error: the pattern has 2 matches, not 1
- 1x error: the value of `find` ends with a space or a tab
- 1x error: `with` has a bad value in braces
- 1x error: `with {` has no value
- 1x error: `where { self._flat_dependant, }` locates 2 lines of fastapi/routing.py@v1
- 1x error: `last { for f in flat_dependant.body_params }` is not in line 1087 of fastapi/dependencies/utils.py@v1
- 1x error: `where { route.dependant, }` locates 2 lines of fastapi/routing.py@v1
- 1x error: `last { } }` is not in line 1079 of tea.go@v1
- 1x error: an empty value goes in a block
- 1x error: the text of `last` is empty
- 1x error: the replacement uses a group that the pattern does not define
- 1x error: file .github/pr-push.yml does not exist
- 1x error: `where { pascal_case }` locates 4 lines of compiler-core/src/strings.rs@v1
- 1x error: the pattern has 4 matches, not 2
- 1x error: `where { hopByHopHeaders.forEach((header) => { }` locates 2 lines of src/helper/proxy/index.ts@v2
- 1x REVERTED tx#2
- 1x error: `first` has a bad value in braces
- 1x error: `with` does not fit the indent of line 319 in okhttp/src/commonJvmAndroid/kotlin/okhttp3/CertificatePinner.kt@v3
- 1x error: `lines N..N` needs a version
- 1x error: file src/middleware/etag/digest.test.ts does not exist
- 1x error: the pattern has 9 matches, not 10
- 1x error: `last { defp build_dispatch(%Route{kind: :match, plug: plug, plug_opts: plug_opts}) do }` is not in line 189 of l
- 1x OK tx#1 line 1: insert pydantic/types.py@v2 1..1 (+1)
- 1x error: `where { def _display(self) -> str: }` locates 2 lines of pydantic/types.py@v3
- 1x error: `where { @Context(ALLOW_TF32=1) }` locates 13 lines of test/opt/test_tensor_cores.py@v1

## Failures

- fastapi-5cd0678fb6: wrong_result: Exit code 3 error: `where` has a bad value in braces --> program:15 | 15 | where { token: ${{ secrets.FASTAPI_LATEST_CHANGES }} | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
- fastapi-b5e1562a1e: wrong_result: Exit code 3 error: `where` has a bad value in braces --> program:12 | 12 | where { runs-on: ubuntu-latest | ^^^^^^^^^^^^^^^^^^^^^^^^ note: write `where { VALUE 
- hono-7195c24860: wrong_result: Exit code 3 error: a value of one line has no block --> program:5 | 5 | with { | ^^^^^^ help: write with { chunk = value.slice(offset) } error: a line of the va
- pydantic-d0ffa0951e: wrong_result: Exit code 3 OK tx#1 line 1: insert pydantic/types.py@v2 1..1 (+1) 1|PLACEHOLDER 2|"""The types module contains custom types used by pydantic.""" REVERTED tx#1 e
