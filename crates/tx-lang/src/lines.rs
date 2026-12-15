//! Reading of one field head. A field is `NAME { value }` on one line or
//! `NAME {` with the value lines below it, closed by `}`. Every other
//! shape gets a diagnostic that names the exact text to write instead.

use std::cmp::Ordering;

use crate::diagnose::{
    close_comment_error, comment_error, each_error, line_number_error, number_prefix,
    starts_comment,
};
use crate::diagnostic::{Diagnostic, clip_line};
use crate::print::{Reason, block_reason, field_lines, leading_field, pad_lines};

pub(crate) const FIELD_NAMES: [&str; 12] = [
    "file", "target", "place", "where", "first", "last", "from", "until", "find", "with", "expect",
    "to",
];
const TEXT_NAMES: [&str; 7] = ["where", "first", "last", "from", "until", "find", "with"];
const FIELD_HELP: &str = "write one field: file, target, place, where, first, last, from, until, \
                          find, with, expect or to";

/// One field of a statement, as the parser read it. `values` holds the
/// value lines. `inner` holds the fields of a `to` field.
#[derive(Debug)]
pub(crate) struct Field {
    pub name: &'static str,
    /// The program line of the head of the field.
    pub line: usize,
    pub block: bool,
    pub values: Vec<String>,
    pub inner: Vec<Field>,
    /// The program line of the closing `}` of a `to` field.
    pub close: usize,
}

impl Field {
    /// The program line of value line `index`.
    pub(crate) fn value_line(&self, index: usize) -> usize {
        if self.block {
            self.line + 1 + index
        } else {
            self.line
        }
    }
}

#[derive(Debug)]
pub(crate) enum Head {
    Close,
    Open {
        name: &'static str,
        indent: usize,
    },
    Inline {
        name: &'static str,
        indent: usize,
        value: String,
    },
}

pub(crate) fn read_head(number: usize, raw: &str) -> Result<Head, Diagnostic> {
    let rest = raw.trim_start();
    let indent = raw.len() - rest.len();
    let rest = rest.trim_end();
    if rest == "}" {
        return Ok(Head::Close);
    }
    if starts_comment(rest) {
        return Err(comment_error(number));
    }
    if let Some(error) = close_comment_error(number, rest) {
        return Err(error);
    }
    if let Some(digits) = number_prefix(rest) {
        return Err(line_number_error(number, digits));
    }
    if rest.starts_with('}') {
        return Err(Diagnostic::new(number, "expected `}`")
            .label("found this line")
            .help("write `}` alone on its line"));
    }
    let word_len = rest
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let lower = rest[..word_len].to_ascii_lowercase();
    let after = &rest[word_len..];
    let Some(name) = FIELD_NAMES.iter().copied().find(|known| *known == lower) else {
        return Err(not_a_field(number, rest, &lower, after));
    };
    if let Some(text) = after.strip_prefix('|') {
        return Err(bar_error(number, name, text));
    }
    if after == " {" {
        return Ok(Head::Open { name, indent });
    }
    if after == " { }" {
        return Ok(Head::Inline {
            name,
            indent,
            value: String::new(),
        });
    }
    if let Some(body) = after.strip_prefix(" { ")
        && let Some(value) = body.strip_suffix(" }")
    {
        if value.is_empty() {
            return Err(wide_empty(number, name));
        }
        return Ok(Head::Inline {
            name,
            indent,
            value: value.to_string(),
        });
    }
    Err(malformed(number, name, rest, after))
}

/// A one-line field that a slip in its braces made unreadable, and the
/// line that tx reads in its place.
pub(crate) struct Repair {
    pub line: String,
    pub note: String,
    /// True when the next line is the `}` of the field: tx drops that line.
    pub drop_next: bool,
}

/// The one reading of a one-line text field with a slip in its braces:
/// a value that ends with `{ ` before the closing ` }`, a closing `}` with
/// no space before it, or no closing `}` when the next line is a field,
/// closes the field, or closes the statement. It returns `None` when the
/// line has another reading, so the parser refuses it.
pub(crate) fn repair_head(raw: &str, next: Option<&str>) -> Option<Repair> {
    let rest = raw.trim_start();
    let indent = raw.len() - rest.len();
    let rest = rest.trim_end();
    let (name, body) = TEXT_NAMES.iter().find_map(|name| {
        let after = rest.strip_prefix(name)?;
        Some((*name, after.strip_prefix(" { ")?))
    })?;
    let mut drop_next = false;
    let (value, slip) = if let Some(value) = body.strip_suffix(" }") {
        let value = value.strip_suffix(' ').filter(|text| text.ends_with('{'))?;
        (value, "had a space after its last `{`, so tx dropped it")
    } else if let Some(value) = body.strip_suffix('}') {
        if !value.ends_with(|ch| !matches!(ch, '{' | '}' | '\\')) || unbalanced(value) {
            return None;
        }
        (
            value,
            "had no space before its closing `}`, so tx added one",
        )
    } else {
        let own_line = field_end(indent, next?)?;
        drop_next = own_line;
        let slip = if own_line {
            "had no closing ` }`, so tx took the rest of the line and the `}` below it as the end"
        } else {
            "had no closing ` }`, so tx took the rest of the line"
        };
        (body, slip)
    };
    Some(Repair {
        line: format!("{}{name} {{ {value} }}", &raw[..indent]),
        note: format!("the value of `{name}` {slip}"),
        drop_next,
    })
}

/// True when the text has more `{` than `}`: a final `}` may close it.
fn unbalanced(text: &str) -> bool {
    text.matches('{').count() > text.matches('}').count()
}

/// How a field ends, from the line after its head. `Some(true)`: a `}`
/// with the indent of the field, which closes the field. `Some(false)`: a
/// field with that indent, or a `}` with a smaller indent, which closes
/// the statement or a `to` field. `None`: any other line.
fn field_end(indent: usize, next: &str) -> Option<bool> {
    let word = next.trim_start();
    let lead = next.len() - word.len();
    if word.trim_end() == "}" {
        return match lead.cmp(&indent) {
            Ordering::Less => Some(false),
            Ordering::Equal => Some(true),
            Ordering::Greater => None,
        };
    }
    let is_field = FIELD_NAMES.iter().any(|name| {
        word.strip_prefix(name)
            .is_some_and(|tail| tail.starts_with(" {"))
    });
    (is_field && lead == indent).then_some(false)
}

/// `NAME {  }`, an empty value with two spaces. Its one spelling has one.
fn wide_empty(number: usize, name: &str) -> Diagnostic {
    Diagnostic::new(number, "an empty value has one space in its braces")
        .at(format!("{name} {{"))
        .help("write")
        .help_lines(pad_lines(field_lines(name, &[""])))
}

/// Check that a value uses the one spelling that the printer writes:
/// the one-line form for a single line that `block_reason` accepts, and
/// the block form for every other value. `lines` is true for a field
/// that holds the new lines of a file, the `with` of every verb but
/// `sub`. Such a field may also hold one line in a block, when the line
/// is not empty: agents write new code as a block.
pub(crate) fn check_form(
    number: usize,
    name: &str,
    block: bool,
    lines: bool,
    values: &[String],
) -> Result<(), Diagnostic> {
    let [only] = values else {
        return Ok(());
    };
    let Some(reason) = block_reason(only) else {
        if !block || (lines && !only.is_empty()) {
            return Ok(());
        }
        return Err(Diagnostic::new(number, "a value of one line has no block")
            .at(format!("{name} {{"))
            .help("write")
            .help_lines(pad_lines(field_lines(name, &[clip_line(only)]))));
    };
    if block {
        return Ok(());
    }
    Err(inline_error(number, name, only, reason))
}

/// The readings of a refused one-line value, each with the line or the
/// block that the printer writes for it. The last reading is the help,
/// so the reply has help lines and no closing form. A reading without a
/// value has no fix.
fn readings(mut error: Diagnostic, name: &str, list: &[(String, Option<&str>)]) -> Diagnostic {
    for (index, (claim, value)) in list.iter().enumerate() {
        let tail = if value.is_some() { ". Write:" } else { "." };
        let text = if list.len() == 1 {
            format!("{claim}{tail}")
        } else {
            format!("reading {}: {claim}{tail}", index + 1)
        };
        let lines = value.map_or_else(Vec::new, |text| {
            pad_lines(field_lines(name, &[clip_line(text)]))
        });
        error = if index + 1 == list.len() {
            error.help(text).help_lines(lines)
        } else {
            error.note(text).note_lines(lines)
        };
    }
    error
}

/// A value that starts with the name of a field and a brace. The same
/// name twice is a slip; another name is a second field.
fn field_name_error(number: usize, name: &str, text: &str) -> Diagnostic {
    let headline = format!("the value of `{name}` starts with a field name and a brace");
    let error = Diagnostic::new(number, headline);
    let mut list = vec![(format!("the value is \"{}\"", clip_line(text)), Some(text))];
    if let Some(field) = leading_field(text) {
        let rest = text.trim_start().strip_prefix(field).unwrap_or_default();
        let inner = rest
            .strip_prefix(" { ")
            .and_then(|body| body.strip_suffix(" }"));
        if field != name {
            list.push((
                "this is a second field. Write each field on its own line".to_string(),
                None,
            ));
        } else if let Some(inner) = inner {
            let claim = format!(
                "the field name is written twice and the value is \"{}\"",
                clip_line(inner)
            );
            list.push((claim, Some(inner)));
        }
    }
    readings(error, name, &list)
}

/// The refusal of a one-line value that needs a block. A text with two
/// readings shows both, each with a fix that tx accepts.
fn inline_error(number: usize, name: &str, text: &str, reason: Reason) -> Diagnostic {
    let read = format!(
        "tx read \"{}\" as the text between \" {{ \" and the last \" }}\"",
        clip_line(text)
    );
    let value = (format!("the value is \"{}\"", clip_line(text)), Some(text));
    let head = |what: &str| Diagnostic::new(number, format!("the value of `{name}` {what}"));
    match reason {
        Reason::FieldName => field_name_error(number, name, text),
        Reason::Space => {
            let fixed = text.trim_end_matches([' ', '\t']);
            let claim = format!(
                "the white space is a typo and the value is \"{}\"",
                clip_line(fixed)
            );
            let error = head("ends with a space or a tab").note(read).note(
                "a one-line value cannot end with white space, because a typo looks the same",
            );
            readings(error, name, &[value, (claim, Some(fixed))])
        }
    }
}

fn bar_error(number: usize, name: &str, text: &str) -> Diagnostic {
    Diagnostic::new(number, "the `|` form is gone")
        .at(format!("{name}|"))
        .note("a field has its value in braces")
        .help("write")
        .help_lines(pad_lines(field_lines(name, &[clip_line(text)])))
}

fn not_a_field(number: usize, rest: &str, lower: &str, after: &str) -> Diagnostic {
    match lower {
        "line" | "lines" | "block" | "region" | "all" | "before" | "after" => {
            bare_error(number, rest, lower, after)
        }
        "each" => each_error(number),
        _ => {
            let shown = rest.split_whitespace().next().unwrap_or(rest);
            Diagnostic::new(number, format!("unknown field `{shown}`"))
                .at(shown)
                .label("not a field")
                .help(FIELD_HELP)
        }
    }
}

/// A field name that has no braces, and a word of the old notation.
fn bare_error(number: usize, rest: &str, word: &str, after: &str) -> Diagnostic {
    let text = after.trim();
    let (field, mut values): (&str, Vec<String>) = match word {
        "to" => return to_error(number),
        "file" => (
            "file",
            text.split_whitespace().map(str::to_string).collect(),
        ),
        "line" | "lines" | "block" | "region" | "all" => ("target", vec![rest.to_string()]),
        "before" | "after" => ("place", vec![rest.to_string()]),
        _ => (word, vec![unquote(text).to_string()]),
    };
    if values.is_empty() || values == [String::new()] {
        let sample = match word {
            "file" => "PATH",
            "expect" => "N",
            "target" => "TARGET",
            "place" => "PLACE",
            _ => "TEXT",
        };
        values = vec![sample.to_string()];
    }
    let headline = if field == word {
        format!("`{word}` has no braces around its value")
    } else {
        format!("`{word}` is the old form; write a `{field}` field")
    };
    let mut error = Diagnostic::new(number, headline).at(word);
    if text != unquote(text) {
        error = error.note("text has no quotes");
    }
    error
        .help("write")
        .help_lines(pad_lines(field_lines(field, &values)))
}

pub(crate) fn to_error(number: usize) -> Diagnostic {
    Diagnostic::new(number, "a `to` field is a block of fields")
        .at("to")
        .help("write")
        .help_lines(["  to {", "    file { PATH }", "    place { PLACE }", "  }"])
}

/// A field name that a bad separator or a bad brace follows.
fn malformed(number: usize, name: &'static str, rest: &str, after: &str) -> Diagnostic {
    let trimmed = after.trim_start();
    if let Some(separator) = trimmed.strip_prefix([':', '=']) {
        let value = separator.trim();
        return Diagnostic::new(number, "a field name has no `:` or `=` after it")
            .at(&trimmed[..1])
            .help("write")
            .help_lines(pad_lines(field_lines(name, &[value])));
    }
    let first = trimmed.split_whitespace().next().unwrap_or("");
    if TEXT_NAMES.contains(&name) && matches!(first, "exact" | "regex") {
        let tail = trimmed[first.len()..].trim();
        let value = tail
            .strip_prefix("{ ")
            .and_then(|inner| inner.strip_suffix(" }"))
            .unwrap_or(tail);
        return Diagnostic::new(number, format!("`{name} {first}` has a mode word"))
            .at(first)
            .note("the notation has no mode words")
            .help("write")
            .help_lines(pad_lines(field_lines(name, &[value])));
    }
    if name == "to" {
        return to_error(number);
    }
    if !after.starts_with(" {") && !after.starts_with('{') {
        return bare_error(number, rest, name, after);
    }
    let braces = after.trim();
    let guess = braces.strip_prefix('{').unwrap_or(braces);
    let guess = guess.strip_suffix('}').unwrap_or(guess).trim();
    // Braces with nothing between them are an empty value in a bad spelling.
    let closed = braces.len() > 1 && braces.starts_with('{') && braces.ends_with('}');
    let value = if guess.is_empty() && !closed {
        "VALUE"
    } else {
        guess
    };
    Diagnostic::new(number, format!("`{name}` has a bad value in braces"))
        .at(after.trim())
        .note(format!(
            "write `{name} {{ VALUE }}` with one space inside each brace"
        ))
        .help("write")
        .help_lines(pad_lines(field_lines(name, &[value])))
}

fn unquote(text: &str) -> &str {
    let Some(quote) = text.chars().next().filter(|ch| matches!(ch, '"' | '\'')) else {
        return text;
    };
    let inner = &text[1..];
    inner.strip_suffix(quote).unwrap_or(inner)
}
