//! The one reference text of the notation. `tx exec --help` and the parse
//! error help blocks both read from here, so they cannot drift apart.

pub(crate) struct VerbEntry {
    pub name: &'static str,
    pub summary: &'static str,
    /// Template block: header at column 0, fields indented two spaces.
    pub form: &'static str,
    pub parts: &'static [&'static str],
}

pub(crate) const VERB_TABLE: [VerbEntry; 6] = [
    VerbEntry {
        name: "replace",
        summary: "put new lines in the place of the target",
        form: "replace {\n  file { PATH }\n  TARGET\n  with { TEXT }\n}",
        parts: &["TARGET"],
    },
    VerbEntry {
        name: "delete",
        summary: "remove the target",
        form: "delete {\n  file { PATH }\n  TARGET\n}",
        parts: &["TARGET"],
    },
    VerbEntry {
        name: "insert",
        summary: "add new lines at a place",
        form: "insert {\n  file { PATH }\n  PLACE\n  with { TEXT }\n}",
        parts: &["PLACE"],
    },
    VerbEntry {
        name: "move",
        summary: "take the target to a place, also in a different file",
        form: "move {\n  file { PATH }\n  TARGET\n  to {\n    file { PATH }\n    PLACE\n  }\n}",
        parts: &["TARGET", "PLACE"],
    },
    VerbEntry {
        name: "sub",
        summary: "replace each match of a pattern in a scope",
        form: "sub {\n  file { PATH }\n  SCOPE\n  find { PATTERN }\n  with { TEXT }\n  expect { N }\n}",
        parts: &["SCOPE"],
    },
    VerbEntry {
        name: "create",
        summary: "make a new file; no file has the path yet",
        form: "create {\n  file { PATH }\n  with { TEXT }\n}",
        parts: &[],
    },
];

const INTRO: &str = r"A program is one or more statements, with one empty line between them.
All statements stage as one transaction, or none do.
Every statement sees the files as they were before the program.

Layout: `VERB {`, then one field on each line after two spaces, then `}`.
Words are lowercase, with one space between them. Fields keep the order shown.
A field is `NAME { value }` on one line. The value is raw text: no quotes,
no escapes. tx reads the text between `NAME { ` and the last ` }` of the line.
Use this form for one line of text. tx does not count braces: a `{` or a `}`
in the text is text, and `last { } }` has the text `}`.
An empty text is `NAME { }`, with one space between the braces.
Use a block when the text starts with a field name and ` {`, or ends with
a space or a tab. Use a block for several lines:
  NAME {
    first line
    second line
  }
A block of one line that fits the one-line form is an error, except in the
`with` of replace, insert and create.
tx removes the indent of NAME plus two spaces from each value line: 4 spaces
for a field of a statement, such as `with`. tx keeps the rest as it is.
A `{` or a `}` in a block is text. Only a `}` at the indent of NAME ends it.";

const TARGET_DEFINITION: &str = r"TARGET is one of:
  target { line }        the one line that contains TEXT
  where { TEXT }

  target { block KIND }  the block that starts at the one line that contains
  where { TEXT }         TEXT; KIND: indent, brace, bracket, paren, para

  target { lines N..N }  a span from a read; write the file as PATH@vN
  first { TEXT }         TEXT is in the first line of the span
  last { TEXT }          TEXT is in the last line of the span
                         an empty TEXT, as in `last { }`: the line has no text

  target { region }      the lines from the one line that contains FROM down
  from { FROM }          to the first line below it that contains UNTIL; that
  until { UNTIL }        line is not part of the region";

const PLACE_DEFINITION: &str = r"PLACE is one of:
  place { before line }        before or after a TARGET: the words of its
  where { TEXT }               target field go in the place, and its other
                               fields go on the lines below
  place { after lines N..N }   a place of one line, as in `after lines 7..7`,
  first { TEXT }               may leave out first and last
  last { TEXT }

  place { before first line }
  place { after last line }";

const SCOPE_DEFINITION: &str = r"SCOPE is one of:
  target { all lines }   the file field can then name several paths
  target { line }        with no where: the one line that find matches
  target { lines 7..7 }  a span of one line may leave out first and last
  TARGET";

const OUTRO: &str = r"Fields:
  file     one or more paths, one on each line of a block; a statement runs
           once for each path; each path must match exactly once, or the
           program fails; a move takes one source path; a create takes
           one path, and no file has that path yet
  where    literal and case-sensitive; it must locate exactly one line;
           if several lines contain it, tx takes the one line that has
           exactly this text
  with     the new lines; in replace, tx aligns them to the indent of the
           first target line; in insert before or after a target, tx adds
           that indent when the first new line has none
           `with { }` is one empty line
           in create: the lines of the new file, with a line end after the last
           in sub: exactly one line; $1 and ${name} are groups, $$ is
           one dollar sign
           a group that the pattern lacks is an error: write ${1}_x for a group
           then text. tx reads $1x as ${1}x, and $name as text when the
           pattern has no group; the reply has a note
  find     a regular expression; put a backslash before . ( ) [ ] { } * +
           ? ^ $ | \ for literal text
  expect   exact total substitutions across all files in the statement;
           must be a whole number above 0
  to       a block of fields for the destination of a move: file, place, and
           the fields of the place

Two statements in one program cannot edit the same line.
An error names the program line and says what to write.
A layout error returns the corrected program.
Exit codes: 0 staged, 2 a selection or a check failed, 3 bad program,
4 stale file.
With no program on stdin for 5 seconds, tx exec exits 3.
TX_EXEC_STDIN_TIMEOUT=<seconds> changes the wait; 0 waits forever.

Example (move a function, fix an import):
  tx exec --intent 'move parse_kv_pairs' <<'TX'
  move {
    file { pipeline.py }
    target { block indent }
    where { def parse_kv_pairs( }
    to {
      file { parsers.py }
      place { after last line }
    }
  }

  sub {
    file { pipeline.py }
    target { all lines }
    find { ^(from parsers import .*)$ }
    with { $1, parse_kv_pairs }
    expect { 1 }
  }
  TX

Example (replace a line span; the one-line form for a `}`):
  tx exec --intent 'clamp timeout' <<'TX'
  replace {
    file { client.rs@v1 }
    target { lines 12..15 }
    first { fn timeout( }
    last { } }
    with {
      fn timeout(secs: u64) -> u64 {
          secs.clamp(1, 30)
      }
    }
  }
  TX

Quote the heredoc delimiter (<<'TX'), or the shell changes $ and backslashes.";

/// Definitions in the order of the reference. A help block lists them in
/// the order SCOPE, PLACE, TARGET.
const PART_DEFINITIONS: [(&str, &str); 3] = [
    ("TARGET", TARGET_DEFINITION),
    ("PLACE", PLACE_DEFINITION),
    ("SCOPE", SCOPE_DEFINITION),
];

pub(crate) fn verb_entry(name: &str) -> Option<&'static VerbEntry> {
    VERB_TABLE.iter().find(|entry| entry.name == name)
}

/// `conjunction` goes before the last name, as in a sentence.
pub(crate) fn verb_list(conjunction: Option<&str>) -> String {
    let mut text = String::new();
    for (index, entry) in VERB_TABLE.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        if let Some(word) = conjunction
            && index == VERB_TABLE.len() - 1
        {
            text.push_str(word);
            text.push(' ');
        }
        text.push_str(entry.name);
    }
    text
}

fn indented(block: &str) -> String {
    let mut text = String::new();
    for (index, line) in block.split('\n').enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str("  ");
        text.push_str(line);
    }
    text
}

fn definition(part: &str) -> &'static str {
    for (name, text) in PART_DEFINITIONS {
        if name == part {
            return text;
        }
    }
    ""
}

/// The text of `tx exec --help`.
pub fn reference() -> String {
    let mut text = String::from(INTRO);
    text.push_str("\n\n");
    for entry in &VERB_TABLE {
        text.push_str(entry.name);
        text.push_str(": ");
        text.push_str(entry.summary);
        text.push('\n');
        text.push_str(&indented(entry.form));
        text.push_str("\n\n");
    }
    for (_, body) in PART_DEFINITIONS {
        text.push_str(body);
        text.push_str("\n\n");
    }
    text.push_str(OUTRO);
    text.push('\n');
    text
}

/// The closing notes of a parse failure: the form of each failed verb with
/// the part definitions that the forms use, and the verb hint. Each note
/// is a complete `note:` block.
pub(crate) fn closing_notes(failed: &[&str], needs_verbs: bool) -> Vec<String> {
    let mut notes = Vec::new();
    let mut used: Vec<&str> = Vec::new();
    for name in failed {
        let Some(entry) = verb_entry(name) else {
            continue;
        };
        notes.push(format!(
            "note: the form of {name}\n{}",
            indented(entry.form)
        ));
        for part in entry.parts {
            if !used.contains(part) {
                used.push(part);
            }
        }
    }
    // SCOPE and PLACE are both written with a TARGET.
    if (used.contains(&"SCOPE") || used.contains(&"PLACE")) && !used.contains(&"TARGET") {
        used.push("TARGET");
    }
    for part in ["SCOPE", "PLACE", "TARGET"] {
        if used.contains(&part)
            && let Some(last) = notes.last_mut()
        {
            last.push_str("\n\n");
            last.push_str(definition(part));
        }
    }
    if needs_verbs {
        notes.push(format!(
            "note: the verbs are {}; tx exec --help prints the notation",
            verb_list(Some("and"))
        ));
    }
    notes
}
