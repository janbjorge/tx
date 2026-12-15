//! The kind of one program line. Leading spaces and tabs do not count.
//! A line is a verb, a field name, the word `end`, a text line that starts
//! with `|`, or blank. Every other line gets a diagnostic.

use crate::diagnose::{bar_error, unknown_line};
use crate::diagnostic::Diagnostic;

pub(crate) const VERBS: [&str; 6] = ["replace", "delete", "insert", "move", "sub", "create"];
pub(crate) const FIELD_NAMES: [&str; 12] = [
    "file", "target", "place", "where", "first", "last", "from", "until", "find", "with", "expect",
    "to",
];

/// One field of a statement, as the parser read it. The text lines of a
/// field follow its name line without a gap, so each has a known program line.
#[derive(Debug)]
pub(crate) struct Field {
    pub name: &'static str,
    /// The program line of the field name.
    pub line: usize,
    pub values: Vec<String>,
}

impl Field {
    /// The program line of value line `index`.
    pub(crate) fn value_line(&self, index: usize) -> usize {
        self.line + 1 + index
    }
}

pub(crate) enum Kind {
    Blank,
    Verb(&'static str),
    Field(&'static str),
    Text(String),
    End,
}

/// The word of `list` that equals `word`.
pub(crate) fn known(list: &[&'static str], word: &str) -> Option<&'static str> {
    for name in list {
        if *name == word {
            return Some(name);
        }
    }
    None
}

pub(crate) fn classify(number: usize, raw: &str) -> Result<Kind, Diagnostic> {
    let body = raw.trim_start_matches([' ', '\t']);
    if let Some(rest) = body.strip_prefix('|') {
        return match rest.strip_prefix(' ') {
            Some(text) => Ok(Kind::Text(text.to_string())),
            None if rest.is_empty() => Ok(Kind::Text(String::new())),
            None => Err(bar_error(number, rest)),
        };
    }
    let word = body.trim_end_matches([' ', '\t']);
    if word.is_empty() {
        return Ok(Kind::Blank);
    }
    if word == "end" {
        return Ok(Kind::End);
    }
    if let Some(verb) = known(&VERBS, word) {
        return Ok(Kind::Verb(verb));
    }
    if let Some(name) = known(&FIELD_NAMES, word) {
        return Ok(Kind::Field(name));
    }
    Err(unknown_line(number, word))
}
