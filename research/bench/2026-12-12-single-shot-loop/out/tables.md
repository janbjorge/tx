## Counts

- tasks 186, programs 558, samples for each task [(3, 186)]
- valid (tx reads the program): 456/558 (81.7%)
- accepted: 433/558 (77.6%)
- correct: 407/558 (72.9%)
- accepted, free reading: 443/558 (79.4%)
- correct, free reading: 413/558 (74.0%)

## Results by group

| group | programs | tasks with one or more |
|---|---|---|
| correct | 407/558 (72.9%) | 156/186 (83.9%) |
| layout | 79/558 (14.2%) | 46/186 (24.7%) |
| wrong | 26/558 (4.7%) | 19/186 (10.2%) |
| addressing | 22/558 (3.9%) | 9/186 (4.8%) |
| form | 17/558 (3.0%) | 14/186 (7.5%) |
| unbucketed | 5/558 (0.9%) | 3/186 (1.6%) |
| guards | 1/558 (0.2%) | 1/186 (0.5%) |
| other | 1/558 (0.2%) | 1/186 (0.5%) |

## Error classes

| found by | exit | class | programs | tasks |
|---|---|---|---|---|
| tx | 3 | layout: the layout is not canonical | 65 | 36 |
| tx | 0 | wrong: indent | 22 | 16 |
| tx | 2 | addressing: Q locates N lines of F@vN | 18 | 7 |
| tx | 3 | form: a value of one line has no block | 12 | 10 |
| tx | 3 | layout: expected Q, `after TARGET`, Q or Q | 7 | 7 |
| tx | 2 | addressing: Q locates no line below line N of F@vN | 3 | 1 |
| tx | 3 | layout: a line of the value of `with` has too little indent | 3 | 3 |
| tx | 3 | layout: the text of `first` is empty | 3 | 2 |
| tx | 3 | unbucketed: list several files one per line in a block | 3 | 1 |
| tx | 3 | form: `where` has a bad value in braces | 2 | 2 |
| tx | 3 | form: `with` has a bad value in braces | 2 | 2 |
| tx | 0 | wrong: other | 2 | 1 |
| tx | 2 | addressing: `where { `gwip` }` locates N lines of F@vN | 1 | 1 |
| tx | 3 | form: the value of `where` ends with a space or a tab | 1 | 1 |
| tx | 3 | guards: expected `first` | 1 | 1 |
| tx | 3 | layout: `with {Q}` | 1 | 1 |
| tx | 2 | other: the pattern has N matches, not N | 1 | 1 |
| tx | 3 | unbucketed: `target` is not a field of a insert statement | 1 | 1 |
| tx | 3 | unbucketed: empty line inside a replace statement | 1 | 1 |
| tx | 0 | wrong: blank+indent | 1 | 1 |
| tx | 0 | wrong: indent+other | 1 | 1 |

## By edit shape

| edit shape | tasks | correct | refused, exit 3 | exit 2 | accepted, wrong files |
|---|---|---|---|---|---|
| delete | 4 | 12/12 (100.0%) | 0/12 (0.0%) | 0/12 (0.0%) | 0/12 (0.0%) |
| insert | 33 | 52/99 (52.5%) | 33/99 (33.3%) | 4/99 (4.0%) | 10/99 (10.1%) |
| inside-line | 26 | 71/78 (91.0%) | 3/78 (3.8%) | 4/78 (5.1%) | 0/78 (0.0%) |
| mixed | 103 | 214/309 (69.3%) | 65/309 (21.0%) | 14/309 (4.5%) | 16/309 (5.2%) |
| replace | 20 | 58/60 (96.7%) | 1/60 (1.7%) | 1/60 (1.7%) | 0/60 (0.0%) |

## By a brace in a changed line

| a brace in a changed line | tasks | correct | refused, exit 3 | exit 2 | accepted, wrong files |
|---|---|---|---|---|---|
| no | 96 | 228/288 (79.2%) | 45/288 (15.6%) | 6/288 (2.1%) | 9/288 (3.1%) |
| yes | 90 | 179/270 (66.3%) | 57/270 (21.1%) | 17/270 (6.3%) | 17/270 (6.3%) |

## By files in the task

| files in the task | tasks | correct | refused, exit 3 | exit 2 | accepted, wrong files |
|---|---|---|---|---|---|
| 1 | 113 | 262/339 (77.3%) | 56/339 (16.5%) | 11/339 (3.2%) | 10/339 (2.9%) |
| 2 or more | 73 | 145/219 (66.2%) | 46/219 (21.0%) | 12/219 (5.5%) | 16/219 (7.3%) |

## By repo

| repo | tasks | correct | refused, exit 3 | exit 2 | accepted, wrong files |
|---|---|---|---|---|---|
| argo-helm | 15 | 43/45 (95.6%) | 2/45 (4.4%) | 0/45 (0.0%) | 0/45 (0.0%) |
| bubbletea | 15 | 23/45 (51.1%) | 15/45 (33.3%) | 5/45 (11.1%) | 2/45 (4.4%) |
| docker-python | 3 | 9/9 (100.0%) | 0/9 (0.0%) | 0/9 (0.0%) | 0/9 (0.0%) |
| fastapi | 15 | 32/45 (71.1%) | 10/45 (22.2%) | 3/45 (6.7%) | 0/45 (0.0%) |
| ghostty | 14 | 32/42 (76.2%) | 9/42 (21.4%) | 0/42 (0.0%) | 1/42 (2.4%) |
| gleam | 15 | 30/45 (66.7%) | 10/45 (22.2%) | 0/45 (0.0%) | 5/45 (11.1%) |
| hono | 15 | 35/45 (77.8%) | 4/45 (8.9%) | 5/45 (11.1%) | 1/45 (2.2%) |
| ohmyzsh | 15 | 41/45 (91.1%) | 2/45 (4.4%) | 1/45 (2.2%) | 1/45 (2.2%) |
| okhttp | 15 | 29/45 (64.4%) | 11/45 (24.4%) | 0/45 (0.0%) | 5/45 (11.1%) |
| phoenix | 15 | 33/45 (73.3%) | 5/45 (11.1%) | 3/45 (6.7%) | 4/45 (8.9%) |
| pydantic | 15 | 36/45 (80.0%) | 4/45 (8.9%) | 0/45 (0.0%) | 5/45 (11.1%) |
| terraform-aws-vpc | 4 | 6/12 (50.0%) | 5/12 (41.7%) | 1/12 (8.3%) | 0/12 (0.0%) |
| tinygrad | 15 | 28/45 (62.2%) | 13/45 (28.9%) | 2/45 (4.4%) | 2/45 (4.4%) |
| tmux | 15 | 30/45 (66.7%) | 12/45 (26.7%) | 3/45 (6.7%) | 0/45 (0.0%) |

## Tasks by the number of correct samples

- 0 of 3: 30/186 (16.1%)
- 1 of 3: 16/186 (8.6%)
- 2 of 3: 29/186 (15.6%)
- 3 of 3: 111/186 (59.7%)

## Accepted programs with wrong files

- 26/433 (6.0%)
- wrong: indent: 22
- wrong: other: 2
- wrong: blank+indent: 1
- wrong: indent+other: 1

## The form of the text fields

- one-line text fields: 3026
- of these, texts that the old rule refuses: 269 in 129 programs
- blocks of one line that fit the one-line form (an error): 11 in 11 programs

## The 21 tasks of arm N, again

- arm N: 26/42 (61.9%) correct
- this run, the same 21 tasks: 39/63 (61.9%) correct
- this run, the other tasks: 368/495 (74.3%) correct

## Tokens, cost and checks

- calls 558, cost 8.3498 USD, 0.0150 USD for each call
- input tokens 3511590, output tokens 505000
- program lines: median 26.0
- models: ['claude-sonnet-5-5']
- calls with a leak marker: 0
- replies with no fenced block: 0
- replies with more than one fenced block: 23
- rows 558, keys 558
