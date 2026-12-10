# ADR-0011: Edit programs use a strict notation

Status: Accepted 2026-12-10; revised 2026-12-10

## Context

Agents often need several edits that succeed together.
`tx batch` takes JSON, and each operation needs a line number from a read.
That read costs one turn. In the project cost model, the number of turns
controls most of the cost.

The [notation research][research] reports three findings. A short syntax
reference with worked examples teaches a new notation best. A strict check
helps when the error carries the repair. A compact notation loses accuracy.

The cost evidence in the draft corpus does not support the notation today.
The owner decided on 2026-12-10 to build it anyway. The bet is this: if
many agents use `tx`, later models learn the notation in training, and the
teaching cost goes away. The measurements stay planned, and they no longer
block the runtime.

## Decision

`tx exec [--intent TEXT] [--diff]` reads an edit program from stdin. The
program stages as one transaction, or it stages nothing. One `tx undo`
reverts the program.

The owner decided on 2026-12-10 to remove the single-edit commands
`replace`, `insert`, `delete`, `move`, and `sub`. The project is
pre-alpha, and breaking changes are accepted. `exec` is the edit command
for agents and people. `batch` stays for scripts.

The notation has one spelling for each meaning. `parse` accepts a program
only if the canonical print of the result equals the input byte for byte.

An error is written for the repair. It has the shape of a Rust compiler
diagnostic, because agents know that shape: a headline, the program line
with a caret, notes, and help. The help holds the text to write, as raw
program lines. One reply lists an error for each statement that fails. A
selection error shows the file lines that the repair needs. A layout
mistake returns the canonical print of the program. Colour and error
codes are not used (ADR-0004).

A statement is a brace group with one fact on each line. Text follows the
first `|` as raw characters to the line end. It has no quotes and no
escapes. A statement cannot contain a statement.

Every statement sees the content before the program. Statements that
change the same line, or insert at the same place, reject the program. The
order of statements has no meaning.

Targets use literal text. A `where|` line locates exactly one line, and a
block starts at that line. Zero or several lines reject the program. This
adds no language parser. A numbered span uses `lines N..N` with `first|`
and `last|` anchors and never snaps to a nearby line.

The parser lives in `tx-lang`, a pure crate with no dependencies. Only
`tx-app` uses it. The program travels to the daemon as plain text.
`tx-lang` also holds the reference text of the notation. `tx exec --help`
prints it and parse errors quote it, so the help and the errors cannot
disagree. `tx-app` exports the text to the CLI.

Version 0 holds proven needs only. A need is proven if a measured task
uses it, or if the removed single-edit commands had it.
[The guide](../exec.md) lists what waits.

Rejected alternatives:

- JSON `batch` only: each operation needs a number from a read, and agents
  must escape every quote and newline in the text.
- An embedded scripting language, or a library in Python or JavaScript: it
  adds an interpreter, and v0 has no loops or conditions to run. A script
  that calls `tx exec` stays possible. No measurement compares the two.
- Quoted text with escapes: code holds quotes, `$`, and backslashes, and
  each escape rule is one more rule to get wrong.
- Statements that see earlier results: the meaning of a statement would
  depend on the order, and an error would be harder to locate.
- Nesting in v0: no measured task needs it. A flat program is easier to
  print in one canonical form.

## Consequences

- An agent can move code and fix an import in one request with no read.
- An agent that writes a wrong layout gets an error with the repair.
- Teaching cost is real today. The notation is longer than a flag where no
  read turn goes away, and the evidence does not yet show a net gain.
- The bet can fail. The planned measurements can show no gain. A later
  decision then settles the future of the notation.
- `exec` is the edit interface for agents and people. `batch` stays for
  scripts, with JSON ops that are unchanged.
- Three conveniences left the CLI with the removed commands. A `sub`
  statement always needs `expect N`. An `insert` statement adds text as
  written, with no indentation to match its anchor. A numbered span never
  snaps to a nearby line. `batch` still offers all three.
- A block does not include the lines above it, such as a decorator.

[research]: https://github.com/janbjorge/tx/blob/main/research/AGENT_NOTATIONS.md
