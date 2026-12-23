//! The help text of the notation, as `tx exec --help` shows it. Its form and
//! length are measured with agents, so change it only with a reason.

const HELP: &str = r#"A program is one or more calls and the line stage() at the very end.
It looks like Python, but tx reads it and does not run it: there are no
variables, loops, f-strings, imports or comments.
All calls stage as one transaction, or none do.
Every call sees the files as they were before the program.

Calls. The arguments are always named, and always in this order:
  replace(file, old, new)          put new lines in the place of the old lines
  replace(files, find, new)        replace each match of a regular expression, in
                                   one or more files; the reply says how many in each
  delete(file, old)                remove the old lines
  insert(file, after, new)         add new lines after the quoted lines;
                                   before= in place of after= puts them above
  move(file, old, after)           take the old lines to another place in the same
                                   file; before= puts them above
  move(file, old, to, after)       take them to a place in the other file to
  create(file, new)                make a new file; no file has the path yet

Code is always in a raw block, also for one line of code. The quotes stand on
their own lines, and the code between them is exact, with the indent of the file:
  old=r"""
      return a
  """,
The block above holds one line, with its four spaces. Inside a real program the
closing quotes start at column 1. An empty line in the block is an empty line.
A block ends only at a line that starts with the three quotes and a comma. All
other quotes are code, with no backslash. If a line of the code itself starts with
three double quotes and a comma, write r''' and ''' around the code.
Only find, and the new that goes with find, are on one line: find=r"""old_name""".

  file       a path, as in file="src/a.py", with no @vN
  to         the path of the other file. A move inside one file has no to.
  files      a list of paths, as in files=["a.py", "b.py"]
  old        whole lines, copied from the file with their indent. They must be
             in exactly one place. If they are in several, add lines above or
             below them. replace must write those in new too. delete and move
             take every quoted line, so delete one of several copies with
             replace. With before= add lines below only, and with after= lines above
             only. With start= add only lines above the end lines, or use old.
  start, end in the place of old, for a long span: start=, then end=. The span
             goes from the start lines down to the first end lines below them,
             and holds both: with the closing } of a function as end, that } is
             replaced, deleted or moved too.
  In a move, blank lines go along only if they are in the block. To put a function
             above another one, quote the blank lines below it too. To put it at
             the end of a file, quote the blank lines above it too.
  after      whole lines, copied from the file, in exactly one place; or
  before     before=; or at="top" or at="bottom" for an edge of the file
  new        the new lines, exact: tx does not align or reindent them
  find       a regular expression, on one line with its quotes
             with find, new is on one line in the same way:
             $1 and ${name} are groups, not \1, and $$ is one dollar
             each file in files must have a match

Two calls in one program cannot edit the same line.
An error names the program line and says what to write.
Exit codes: 0 staged, 2 usage error, 3 program failed, 4 conflict or stale,
5 I/O failure.
With no program on stdin for 5 seconds, tx exec exits 2.
TX_EXEC_STDIN_TIMEOUT=<seconds> changes the wait; 0 waits forever.

Example (move a function, fix an import):
tx exec --intent 'move parse_kv_pairs' <<'TX'
move(
    file="pipeline.py",
    start=r"""


def parse_kv_pairs(text):
""",
    end=r"""
    return pairs
""",
    to="parsers.py",
    at="bottom",
)
replace(
    files=["pipeline.py"],
    find=r"""^(from parsers import .*)$""",
    new=r"""$1, parse_kv_pairs""",
)
stage()
TX

Example (replace lines):
tx exec --intent 'clamp timeout' <<'TX'
replace(
    file="client.rs",
    old=r"""
fn timeout(secs: u64) -> u64 {
    secs
""",
    new=r"""
fn timeout(secs: u64) -> u64 {
    secs.clamp(1, 30)
""",
)
stage()
TX

Quote the heredoc delimiter (<<'TX'), or the shell changes $ and backslashes.
"#;

/// The help text of the notation.
pub fn reference() -> &'static str {
    HELP
}
