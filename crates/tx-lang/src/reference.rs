//! The one reference text of the notation. `tx exec --help` and the parse
//! error help blocks both read from here, so they cannot drift apart.

pub(crate) struct VerbEntry {
    pub name: &'static str,
    pub summary: &'static str,
    /// Template block: header at column 0, fields indented two spaces.
    pub form: &'static str,
    pub parts: &'static [&'static str],
}

pub(crate) const VERB_TABLE: [VerbEntry; 5] = [
    VerbEntry {
        name: "replace",
        summary: "put new lines in the place of the target",
        form: "replace {\n  file PATH\n  TARGET\n  with|TEXT\n}",
        parts: &["TARGET"],
    },
    VerbEntry {
        name: "delete",
        summary: "remove the target",
        form: "delete {\n  file PATH\n  TARGET\n}",
        parts: &["TARGET"],
    },
    VerbEntry {
        name: "insert",
        summary: "add new lines at a place",
        form: "insert {\n  file PATH\n  PLACE\n  with|TEXT\n}",
        parts: &["PLACE"],
    },
    VerbEntry {
        name: "move",
        summary: "take the target to a place, also in a different file",
        form: "move {\n  file PATH\n  TARGET\n  to file PATH\n  to PLACE\n}",
        parts: &["TARGET", "PLACE"],
    },
    VerbEntry {
        name: "sub",
        summary: "replace each match of a pattern in a scope",
        form: "sub {\n  file PATH\n  SCOPE\n  find|PATTERN\n  with|TEXT\n  expect N\n}",
        parts: &["SCOPE"],
    },
];

const INTRO: &str = r"A program is one or more statements, with one empty line between them.
All statements stage as one transaction, or none do.
Every statement sees the files as they were before the program.

Layout: `VERB {`, then one field on each line after two spaces, then `}`.
Words are lowercase, with one space between them. Fields keep the order shown.
Text after `|` is raw to the line end: no quotes, no escapes.";

const TARGET_DEFINITION: &str = r"TARGET is one of:
  line                 the one line that contains TEXT
  where|TEXT

  block KIND           the block that starts at the one line that contains TEXT
  where|TEXT           KIND: indent, brace, bracket, paren, para

  lines N..N           a span from a read; write the file as PATH@vN
  first|TEXT           TEXT is in the first line of the span
  last|TEXT            TEXT is in the last line of the span

  region               the lines from the one line that contains FROM down to
  from|FROM            the first line below it that contains UNTIL; that line
  until|UNTIL          is not part of the region";

const PLACE_DEFINITION: &str = r"PLACE is one of:
  before TARGET
  after TARGET
  before first line
  after last line";

const SCOPE_DEFINITION: &str = r"SCOPE is one of:
  all lines            the file line can then name several paths
  TARGET";

const OUTRO: &str = r"Fields:
  where|TEXT     literal and case-sensitive; it must locate exactly one line
  with|TEXT      one line of new text; repeat the line for more lines; tx adds no indentation
                 in sub: exactly one line; $1 and ${name} are groups, $$ is one dollar sign
                 a group that the pattern lacks is an error: write ${1}_x, not $1_x
  find|PATTERN   a regular expression; put a backslash before . ( ) [ ] { } * + ? ^ $ | \ for literal text
  expect N       the exact number of substitutions in all files of the statement
  to             each line of a move destination starts with `to`, also its locating lines

An error names the program line and says what to write.
A layout error returns the corrected program.
Exit codes: 0 staged, 2 a selection or a check failed, 3 bad program, 4 stale file.

Example (move a function, fix an import):
  tx exec --intent 'move parse_kv_pairs' <<'TX'
  move {
    file pipeline.py
    block indent
    where|def parse_kv_pairs(
    to file parsers.py
    to after last line
  }

  sub {
    file pipeline.py
    all lines
    find|^(from parsers import .*)$
    with|$1, parse_kv_pairs
    expect 1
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
