# ADR-0013: Read commands print addresses and read them back

Status: Accepted 2026-12-20; revised 2026-12-26

## Context

An agent finds a target, reads it, and then edits it. Each step used to
need the agent to copy paths and line numbers from one reply into the next
command. Each copy costs tokens and can introduce a typo.

`tx find` already prints a `path@vN` header and then `LINE:TEXT` hits.
`tx ls` prints the same `path@vN` header for each file.
No command read that text back.

Each call also costs a full turn, which sends the whole context again. In
[public agent sessions][study], most agents read one range in each call.
`tx peek` took one range too, in a form of its own:
`tx peek a.rs 40..80`.

## Decision

The address of a file is `path@vN`. The address of a hit is `LINE:` below
its file. Every read command prints addresses in this one form.

A path of `-` makes a read command read addresses from stdin:

- `tx find PATTERN -` searches the files on stdin.
- `tx peek -` shows each hit line with 3 lines of context. Hits that
  touch share one span.
- `tx outline -` shows the outline of each file on stdin.

A line that is not an address is ignored, so the whole reply of `tx find`
or `tx ls` is valid input. With no address, the command prints
`0 addresses` and exits 1. `tx peek -` with files but no hit lines exits 2.
Another target next to `-` exits 2.

A read takes many targets in one call. A target is a path, or a path with
its lines: `tx peek a.rs:1-40,90-120 b.rs:brace:30 c.rs`. The lines are
`N`, `N-M`, or the block `KIND:N`, with commas between. `tx outline` takes
only `N`. Each target stands alone, so no argument changes the meaning of
the next one. The replies of `tx` print a range as `N-M` too.

Models know this form. Compilers, `grep -n` and editors name a line as
`PATH:LINE`, and `N-M` with commas is the list of [POSIX `cut`][cut]. In
[public sessions][notation], models wrote `a.rs:40-80` 1,640 times in their
prose, and `a.rs 40..80` once. The `40,80p` of `sed` is not a model here:
after a path and a colon, models use the comma for separate lines.

Bad lines such as `a.rs:40..80`, and lines with no path such as `40-80`,
exit 2 before any read and name the right form. They are not taken for a
missing file. A file whose name has no letter needs `./` before it.

The other commands take many targets too. `tx log`, `tx diff`, `tx commit`
and `tx reload` take many paths, and a directory means the files below it.
`tx diff --tx` repeats, and `tx undo` takes many IDs. `tx find` keeps one
regex, because `a|b` finds both. `tx run` keeps one command, because
`sh -c` runs several.

`tx find` takes `-i`, `-g GLOB` and `-A N`, because agents typed these flags
of other tools and lost a call to each refusal. The lines that `-A` adds print
as `LINE|TEXT`, the gutter of `tx peek`. They are not addresses, so a chain
ignores them. There is no `-C`: `tx peek -` shows both sides of a hit, and
the refusal says so.

The `-` is explicit. A command that read stdin on its own would hang when
a caller leaves stdin open, as many agent harnesses do.

`tx ls [path...] [--match REGEX] [--max N]` lists files as `path@vN`. It
follows the same ignore files as `tx find`: `.gitignore`, `.ignore`,
`.rgignore`, `.fdignore`, and the Git exclude files, with or without a Git
repository.

## Consequences

- A chain such as `tx find 'fn main' | tx peek -` needs no copied text.
- There is no JSON mode. Callers read the plain text.
- The old form `tx peek a.rs 40..80` fails. The error shows the new one.
- `peek` and `outline` send one request for each range, block or file.
  All requests of a call use one open state database. Each request
  still runs in its own transaction, because a read saves a read mark
  and an event. A target that fails does not stop the others, and the
  exit code is the highest one.
- `log`, `diff` and `undo` send all their paths or IDs in one request. So
  a transaction or a file prints once, and an undo takes all IDs or none.
  A repeated `diff --tx` sends one request for each ID.
- A change to the address grammar changes this interface. Change this
  record with it.

[cut]: https://pubs.opengroup.org/onlinepubs/9799919799/utilities/cut.html
[notation]: https://github.com/janbjorge/tx/blob/main/research/bench/2026-12-26-range-notation/README.md
[study]: https://github.com/janbjorge/tx/blob/main/research/bench/2026-12-26-tool-tokens/README.md
