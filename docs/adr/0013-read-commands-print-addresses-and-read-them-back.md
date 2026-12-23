# ADR-0013: Read commands print addresses and read them back

Status: Accepted 2026-12-20; revised 2026-12-23

## Context

An agent finds a target, reads it, and then edits it. Each step used to
need the agent to copy paths and line numbers from one reply into the next
command. Each copy costs tokens and can introduce a typo.

`tx find` already prints a `path@vN` header and then `LINE:TEXT` hits.
`tx ls` prints the same `path@vN` header for each file.
No command read that text back.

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
A span, a block, or a line next to `-` exits 2.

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
- `peek -` and `outline -` send one request for each span or file.
  All requests of a chain use one open state database. Each request
  still runs in its own transaction, because a read saves a read mark
  and an event.
- A change to the address grammar changes this interface. Change this
  record with it.
