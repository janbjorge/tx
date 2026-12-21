//! The one reference text of the notation. `tx exec --help` and the parse
//! error help blocks both read from here, so they cannot drift apart.

pub(crate) struct VerbEntry {
    pub name: &'static str,
    pub summary: &'static str,
    /// Template program: verb at column 0, fields at two spaces, text at four.
    pub form: &'static str,
    pub parts: &'static [&'static str],
}

pub(crate) const VERB_TABLE: [VerbEntry; 6] = [
    VerbEntry {
        name: "replace",
        summary: "put new lines in the place of the target",
        form: "replace\n  file\n    | PATH\n  TARGET\n  with\n    | TEXT",
        parts: &["TARGET"],
    },
    VerbEntry {
        name: "delete",
        summary: "remove the target",
        form: "delete\n  file\n    | PATH\n  TARGET",
        parts: &["TARGET"],
    },
    VerbEntry {
        name: "insert",
        summary: "add new lines at a place",
        form: "insert\n  file\n    | PATH\n  PLACE\n  with\n    | TEXT",
        parts: &["PLACE"],
    },
    VerbEntry {
        name: "move",
        summary: "take the target to a place, also in a different file",
        form: "move\n  file\n    | PATH\n  TARGET\n  to\n    | PATH\n  PLACE",
        parts: &["TARGET", "PLACE"],
    },
    VerbEntry {
        name: "sub",
        summary: "replace each match of a pattern in a scope; with is one line",
        form: "sub\n  file\n    | PATH\n  SCOPE\n  find\n    | PATTERN\n  with\n    | TEXT\n  expect\n    | N",
        parts: &["SCOPE"],
    },
    VerbEntry {
        name: "create",
        summary: "make a new file; no file has the path yet",
        form: "create\n  file\n    | PATH\n  with\n    | TEXT",
        parts: &[],
    },
];

const INTRO: &str = r"A program is one or more statements and one `end` line at the very end.
Each verb form below is one statement. A program with several statements
writes `end` once, after the last statement.
All statements stage as one transaction, or none do.
Every statement sees the files as they were before the program.

Layout: a verb alone on a line. Then the fields, each in order: the field
name alone on a line, then one or more text lines. A text line is `| ` (a
pipe and one space) and then the text. A lone `|` is an empty line.
The text is exact: tx writes it as written, in every verb. It has no
quotes and no escapes. Braces, `$`, a backslash and `|` are text.
Spaces before a line, and blank lines between statements and fields, do
not count. A blank line between two text lines of one field is an error.
Verbs, field names, and the words of a place or target are lowercase.
Fields keep the order shown. A program with no `end` line fails, and
nothing is staged. tx does not repair a program: an error says what to write.";

const TARGET_DEFINITION: &str = r"TARGET is one of:
  target                    the one line that contains TEXT
    | line
  where
    | TEXT

  target                    the block that starts at the one line that
    | block KIND            contains TEXT; KIND is indent, brace, bracket,
  where                     paren, or para
    | TEXT

  target                    a span from a read; write the file as PATH@vN
    | lines N..N            TEXT in first is in the first line of the span
  first                     TEXT in last is in the last line of the span
    | TEXT                  an empty line, as in a lone `|`: the line has
  last                      no text
    | TEXT

  target                    the lines from the one line that contains FROM
    | region                down to the first line below it that contains
  from                      UNTIL; that line is not part of the region
    | FROM
  until
    | UNTIL

Each of target, where, first, last, from and until takes one line.";

const PLACE_DEFINITION: &str = r"PLACE is one of:
  place                     before or after a TARGET: the words of its
    | before line           target field go in the place, and its other
  where                     fields follow it
    | TEXT

  place                     a place of one line, as in `after lines 7..7`,
    | after lines N..N      may leave out first and last
  first
    | TEXT
  last
    | TEXT

  place
    | before first line
  place
    | after last line

In a move, the PLACE follows the `to` field.

Each of place, where, first and last takes one line.";

const SCOPE_DEFINITION: &str = r"SCOPE is one of:
  target                    the file field can then name several paths
    | all lines
  target                    with no where: the one line that find matches
    | line
  target                    a span of one line may leave out first and last
    | lines 7..7
  TARGET";

const OUTRO: &str = r"Fields:
  file     one or more paths, one on each text line; a statement runs
           once for each path; each path must match exactly once, or the
           program fails; a move takes one source path; a create takes
           one path, and no file has that path yet
  where    literal and case-sensitive; it must locate exactly one line;
           if several lines contain it, tx takes the one line that has
           exactly this text
  with     the new lines, exact: tx does not align or reindent them
           a lone `|` is one empty line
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
  to       the destination file of a move; the PLACE after it is the
           destination place; the fields before it are the source, so a
           move can have two where fields

Two statements in one program cannot edit the same line.
An error names the program line and says what to write.
Exit codes: 0 staged, 2 usage error, 3 program failed, 4 conflict or stale,
5 I/O failure.
With no program on stdin for 5 seconds, tx exec exits 2.
TX_EXEC_STDIN_TIMEOUT=<seconds> changes the wait; 0 waits forever.

Example (move a function, fix an import):
  tx exec --intent 'move parse_kv_pairs' <<'TX'
  move
    file
      | pipeline.py
    target
      | block indent
    where
      | def parse_kv_pairs(
    to
      | parsers.py
    place
      | after last line

  sub
    file
      | pipeline.py
    target
      | all lines
    find
      | ^(from parsers import .*)$
    with
      | $1, parse_kv_pairs
    expect
      | 1
  end
  TX

Example (replace a line span; a `}` is text):
  tx exec --intent 'clamp timeout' <<'TX'
  replace
    file
      | client.rs@v1
    target
      | lines 12..15
    first
      | fn timeout(
    last
      | }
    with
      | fn timeout(secs: u64) -> u64 {
      |     secs.clamp(1, 30)
      | }
  end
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
