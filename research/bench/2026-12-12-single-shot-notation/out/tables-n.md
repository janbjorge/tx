## Counts

A and C are the recorded arms (old parser). N is the new parser with the new help.

| arm | programs | valid | accepted | correct | accepted, free reading | correct, free reading |
|---|---|---|---|---|---|---|
| A | 42 | 26/42 (61.9%) | 23/42 (54.8%) | 20/42 (47.6%) | 37/42 (88.1%) | 32/42 (76.2%) |
| C | 42 | 36/42 (85.7%) | 32/42 (76.2%) | 29/42 (69.0%) | 32/42 (76.2%) | 29/42 (69.0%) |
| N | 42 | 36/42 (85.7%) | 30/42 (71.4%) | 26/42 (61.9%) | 31/42 (73.8%) | 27/42 (64.3%) |

## Results by group (strict)

| group | A | C | N |
|---|---|---|---|
| correct | 20/42 (47.6%) | 29/42 (69.0%) | 26/42 (61.9%) |
| addressing | 3/42 (7.1%) | 4/42 (9.5%) | 6/42 (14.3%) |
| form | 16/42 (38.1%) | 0/42 (0.0%) | 1/42 (2.4%) |
| layout | 0/42 (0.0%) | 5/42 (11.9%) | 5/42 (11.9%) |
| place | 0/42 (0.0%) | 1/42 (2.4%) | 0/42 (0.0%) |
| wrong | 3/42 (7.1%) | 3/42 (7.1%) | 4/42 (9.5%) |

## Error classes of arm N (strict)

| found by | exit | class | programs |
|---|---|---|---|
| tx | 2 | addressing: Q locates N lines of F@vN | 4 |
| tx | 0 | wrong: indent | 3 |
| tx | 2 | addressing: Q locates no line below line N of F@vN | 2 |
| tx | 3 | layout: a line of the value of `with` has too little indent | 2 |
| tx | 3 | layout: the layout is not canonical | 2 |
| tx | 3 | form: a value of one line has no block | 1 |
| tx | 3 | layout: expected Q, `after TARGET`, Q or Q | 1 |
| tx | 0 | wrong: other | 1 |

## The form of the text fields in arm N

- one-line text fields: 401
- of these, texts that the old rule refuses: 71 in 27 programs
- blocks of one line: 1
- of these, texts that fit the one-line form (an error): 1 in 1 programs

## Per task: correct programs of the 2 samples (strict)

| task | A | C | N |
|---|---|---|---|
| bubbletea-18d6fa3b34 | 1/2 | 0/2 | 0/2 |
| docker-python-6c812a5b75 | 2/2 | 2/2 | 1/2 |
| fastapi-f75181e4ad | 2/2 | 2/2 | 2/2 |
| ghostty-241a7bca3b | 2/2 | 2/2 | 2/2 |
| ghostty-5bc6588e43 | 0/2 | 1/2 | 0/2 |
| ghostty-e8b858cc66 | 0/2 | 2/2 | 1/2 |
| gleam-b856a305b4 | 2/2 | 2/2 | 2/2 |
| gleam-e469c46428 | 1/2 | 2/2 | 2/2 |
| hono-241ae4c72b | 1/2 | 1/2 | 2/2 |
| hono-28e8572cd2 | 1/2 | 2/2 | 2/2 |
| hono-720b566290 | 0/2 | 1/2 | 1/2 |
| hono-f6aa913c3f | 1/2 | 2/2 | 2/2 |
| okhttp-30aa589761 | 0/2 | 1/2 | 2/2 |
| okhttp-4e884abb1a | 0/2 | 1/2 | 2/2 |
| okhttp-6846f1f679 | 1/2 | 2/2 | 1/2 |
| phoenix-091fcb05bc | 1/2 | 1/2 | 0/2 |
| phoenix-bbbf31dda6 | 2/2 | 2/2 | 2/2 |
| pydantic-199b6ff8c1 | 1/2 | 0/2 | 0/2 |
| tinygrad-22ffff3258 | 0/2 | 0/2 | 0/2 |
| tmux-853977c7b6 | 2/2 | 2/2 | 2/2 |
| tmux-fd82e25383 | 0/2 | 1/2 | 0/2 |

## Tasks with a correct program in each sample (strict)

- A: 6/21 (28.6%)
- C: 11/21 (52.4%)
- N: 11/21 (52.4%)

## Tasks compared: correct programs of the samples (strict)

| arms | tasks where the first arm has more | equal | fewer | sign test, two-sided p |
|---|---|---|---|---|
| N against A | 8 | 9 | 4 | 0.388 |
| N against C | 3 | 12 | 6 | 0.508 |

## Accepted programs with a wrong result (strict)

- A: 3/23 (13.0%)
- C: 3/32 (9.4%)
- N: 4/30 (13.3%)

## Tokens and cost

| arm | calls | prompt chars | output tokens | program lines | program chars | cost USD | USD per call |
|---|---|---|---|---|---|---|---|
| A | 42 | 456662 | 78480 | 2595 | 73830 | 1.2421 | 0.0296 |
| C | 42 | 455528 | 72815 | 2570 | 74289 | 1.1852 | 0.0282 |
| N | 42 | 456452 | 72577 | 2551 | 74137 | 1.2066 | 0.0287 |

## Checks of arm N

- rows: 42, keys: 42, tasks: 21
- models: ['claude-sonnet-5-5']
- calls with a leak marker: 0
- replies with no fenced block: 0
- replies with more than one fenced block: 1
- prompts with the task text of arm A: 21 of 21
