## Counts

| arm | programs | valid | accepted | correct | accepted, free reading | correct, free reading |
|---|---|---|---|---|---|---|
| A | 42 | 26/42 (61.9%) | 23/42 (54.8%) | 20/42 (47.6%) | 37/42 (88.1%) | 32/42 (76.2%) |
| B | 42 | 27/42 (64.3%) | 25/42 (59.5%) | 23/42 (54.8%) | 25/42 (59.5%) | 23/42 (54.8%) |
| C | 42 | 36/42 (85.7%) | 32/42 (76.2%) | 29/42 (69.0%) | 32/42 (76.2%) | 29/42 (69.0%) |

## Results by group (strict)

| group | A | B | C |
|---|---|---|---|
| correct | 20/42 (47.6%) | 23/42 (54.8%) | 29/42 (69.0%) |
| wrong | 3/42 (7.1%) | 2/42 (4.8%) | 3/42 (7.1%) |
| form | 16/42 (38.1%) | 0/42 (0.0%) | 0/42 (0.0%) |
| layout | 0/42 (0.0%) | 9/42 (21.4%) | 5/42 (11.9%) |
| addressing | 3/42 (7.1%) | 2/42 (4.8%) | 4/42 (9.5%) |
| place | 0/42 (0.0%) | 6/42 (14.3%) | 1/42 (2.4%) |

## Error classes (strict)

| arm | found by | exit | class | programs |
|---|---|---|---|---|
| A | tx | 3 | form: the value of `where` has braces that do not match | 5 |
| A | tx | 3 | form: the value of `first` has braces that do not match | 4 |
| A | tx | 2 | addressing: Q locates N lines of F@vN | 2 |
| A | tx | 3 | form: the value of `last` has braces that do not match | 2 |
| A | tx | 3 | form: the value of `with` has braces that do not match | 2 |
| A | tx | 0 | wrong: indent | 2 |
| A | tx | 2 | addressing: Q is not in line N of F@vN | 1 |
| A | tx | 3 | form: a value of one line has no block | 1 |
| A | tx | 3 | form: the value of `from` has braces that do not match | 1 |
| A | tx | 3 | form: the value of `where` ends with " }" | 1 |
| A | tx | 0 | wrong: other | 1 |
| B | checker | - | layout: an empty value line that holds spaces | 8 |
| B | tx | 3 | place: the value of `place` ends with " }" | 5 |
| B | tx | 2 | addressing: Q locates N lines of F@vN | 2 |
| B | tx | 0 | wrong: indent | 2 |
| B | checker | - | layout: a value line with too little indent | 1 |
| B | tx | 3 | place: the value of `place` has braces that do not match | 1 |
| C | tx | 2 | addressing: Q locates N lines of F@vN | 4 |
| C | checker | - | layout: an empty value line that holds spaces | 4 |
| C | tx | 0 | wrong: other | 2 |
| C | tx | 3 | layout: the text of `last` is empty | 1 |
| C | tx | 3 | place: the value of `place` ends with " }" | 1 |
| C | tx | 0 | wrong: indent | 1 |

## Strict against free reading

| arm | strict result | free result | programs |
|---|---|---|---|
| A | form | addressing | 2 |
| A | form | correct | 12 |
| A | form | wrong | 2 |

## Tokens and cost

| arm | calls | prompt chars | input tokens | output tokens | output tokens per call | program lines | program chars | cost USD | USD per call |
|---|---|---|---|---|---|---|---|---|---|
| A | 42 | 456662 | 308856 | 78480 | 1869 | 2595 | 73830 | 1.2421 | 0.0296 |
| B | 42 | 454394 | 308184 | 69161 | 1647 | 3219 | 74574 | 1.1475 | 0.0273 |
| C | 42 | 455528 | 308730 | 72815 | 1734 | 2570 | 74289 | 1.1852 | 0.0282 |
| all | 126 | 1366584 | 925770 | 220456 | 1750 | 8384 | 222693 | 3.5748 | 0.0284 |

## Per task: correct programs of the samples (strict)

| task | A | B | C |
|---|---|---|---|
| bubbletea-18d6fa3b34 | 1/2 | 0/2 | 0/2 |
| docker-python-6c812a5b75 | 2/2 | 1/2 | 2/2 |
| fastapi-f75181e4ad | 2/2 | 2/2 | 2/2 |
| ghostty-241a7bca3b | 2/2 | 2/2 | 2/2 |
| ghostty-5bc6588e43 | 0/2 | 1/2 | 1/2 |
| ghostty-e8b858cc66 | 0/2 | 1/2 | 2/2 |
| gleam-b856a305b4 | 2/2 | 2/2 | 2/2 |
| gleam-e469c46428 | 1/2 | 2/2 | 2/2 |
| hono-241ae4c72b | 1/2 | 0/2 | 1/2 |
| hono-28e8572cd2 | 1/2 | 2/2 | 2/2 |
| hono-720b566290 | 0/2 | 0/2 | 1/2 |
| hono-f6aa913c3f | 1/2 | 1/2 | 2/2 |
| okhttp-30aa589761 | 0/2 | 1/2 | 1/2 |
| okhttp-4e884abb1a | 0/2 | 0/2 | 1/2 |
| okhttp-6846f1f679 | 1/2 | 1/2 | 2/2 |
| phoenix-091fcb05bc | 1/2 | 2/2 | 1/2 |
| phoenix-bbbf31dda6 | 2/2 | 1/2 | 2/2 |
| pydantic-199b6ff8c1 | 1/2 | 1/2 | 0/2 |
| tinygrad-22ffff3258 | 0/2 | 0/2 | 0/2 |
| tmux-853977c7b6 | 2/2 | 2/2 | 2/2 |
| tmux-fd82e25383 | 0/2 | 1/2 | 1/2 |

## Tasks with a correct program in each sample (strict)

- A: 6/21 (28.6%)
- B: 7/21 (33.3%)
- C: 11/21 (52.4%)

## Tasks compared: correct programs of the samples (strict)

| arms | tasks where the first arm has more | equal | fewer | sign test, two-sided p |
|---|---|---|---|---|
| B against A | 7 | 10 | 4 | 0.549 |
| C against A | 10 | 9 | 2 | 0.039 |
| C against B | 8 | 11 | 2 | 0.109 |

## Accepted programs with a wrong result

- A: strict 3/23 (13.0%), free reading 5/37 (13.5%)
- B: strict 2/25 (8.0%), free reading 2/25 (8.0%)
- C: strict 3/32 (9.4%), free reading 3/32 (9.4%)

## Checks

- models: ['claude-sonnet-5-5']
- calls with a leak marker: 0
- replies with no fenced block: 0
- replies with more than one fenced block: 0
- replies with more than 20 characters outside the block: 1
- B or C programs that the checker took and tx then refused for the form of a value: 0
