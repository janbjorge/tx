//! Diagnostics for lines that no valid program holds. Each check reads one
//! line and names the exact text that the agent must write instead.

use crate::ast::Help;
use crate::diagnostic::{Diagnostic, clip_line};
use crate::lines::{FIELD_NAMES, VERBS, known};
use crate::print::field_lines;

const COMMENT_MARKERS: [&str; 4] = ["#", "//", "--", "/*"];
const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const INSERT_END: [&str; 8] = [
    "insert",
    "  file",
    "    | PATH",
    "  place",
    "    | after last line",
    "  with",
    "    | TEXT",
    "end",
];
const INSERT_START: [&str; 8] = [
    "insert",
    "  file",
    "    | PATH",
    "  place",
    "    | before first line",
    "  with",
    "    | TEXT",
    "end",
];
const SUB_FORM: [&str; 12] = [
    "sub",
    "  file",
    "    | PATH",
    "  target",
    "    | all lines",
    "  find",
    "    | PATTERN",
    "  with",
    "    | TEXT",
    "  expect",
    "    | N",
    "end",
];

pub(crate) fn starts_comment(text: &str) -> bool {
    for marker in COMMENT_MARKERS {
        if text.starts_with(marker) {
            return true;
        }
    }
    false
}

pub(crate) fn comment_error(number: usize) -> Diagnostic {
    Diagnostic::new(number, "the notation has no comments")
        .help("remove this line; give the reason with `tx exec --intent TEXT`")
}

/// The digits of a leading `12|`, as `tx peek` prints them.
pub(crate) fn number_prefix(text: &str) -> Option<&str> {
    let rest = text.trim_start_matches(DIGITS);
    let digits = text.len() - rest.len();
    if digits == 0 || !rest.starts_with('|') {
        return None;
    }
    Some(&text[..digits])
}

pub(crate) fn line_number_error(number: usize, digits: &str) -> Diagnostic {
    Diagnostic::new(number, "a line starts with a line number")
        .at(format!("{digits}|"))
        .note("line numbers come from a read; they are not part of a program")
        .help(format!("remove the `{digits}|` before the text"))
}

pub(crate) fn each_error(number: usize) -> Diagnostic {
    Diagnostic::new(number, "`each` is not in v0").help("write one statement for each target")
}

/// Error 1: a text line whose `|` has no space after it. `rest` is the text
/// after the `|`.
pub(crate) fn bar_error(number: usize, rest: &str) -> Diagnostic {
    Diagnostic::new(number, "expected a space after '|'")
        .at("|")
        .help(format!("write '| {}'", clip_line(rest)))
}

/// Error 2: a blank line between the lines of one field. `number` is the
/// blank line.
pub(crate) fn blank_error(number: usize, name: &str) -> Diagnostic {
    Diagnostic::new(number, format!("blank line inside '{name}'"))
        .label("this line is blank")
        .help("write '|' for an empty line")
}

/// Error 3 for a line of the old brace notation.
pub(crate) fn brace_error(number: usize) -> Diagnostic {
    Diagnostic::new(number, "tx exec has no braces")
        .note("write a field name alone on its line, then each line of its text after '| '")
        .help("write the statement without braces, and end the program with `end`")
}

/// Error 4: text on the line of a verb, a field name or `end`.
pub(crate) fn text_after_error(number: usize, name: &str, rest: &str) -> Diagnostic {
    let rest = rest.trim();
    if name == "end" {
        return Diagnostic::new(number, "'end' stands alone on its line")
            .at(rest)
            .help("write 'end' alone, and each other line of the program above it");
    }
    if known(&VERBS, name).is_some() {
        return Diagnostic::new(number, "a verb stands alone on its line")
            .at(rest)
            .help(format!(
                "write '{name}' and then a field name on the next line"
            ));
    }
    Diagnostic::new(number, "a field name stands alone on its line")
        .at(rest)
        .help(format!("write '{name}' and then '| {}'", clip_line(rest)))
}

/// Error 5: a field name with no text line below it.
pub(crate) fn no_text_error(number: usize, name: &str) -> Diagnostic {
    Diagnostic::new(number, format!("expected a '| ' line after '{name}'"))
        .at(name)
        .label("this field has no text")
        .help("write '| TEXT' on the line below the field name")
}

/// Error 7: the program ends with no `end` line. `number` is its last line.
pub(crate) fn no_end_error(number: usize) -> Diagnostic {
    Diagnostic::new(number, "the program has no 'end' line")
        .note("the program may be cut off; nothing is staged")
        .help("write 'end' on its own line after the last field")
}

pub(crate) fn end_needs_line_end(number: usize) -> Diagnostic {
    Diagnostic::new(number, "the 'end' line has no line end")
        .help("end the 'end' line with a line end")
}

pub(crate) fn after_end_error(number: usize) -> Diagnostic {
    Diagnostic::new(number, "text after the 'end' line")
        .help("remove this line; the program ends at 'end'")
}

pub(crate) fn outside_error(number: usize, what: &str) -> Diagnostic {
    Diagnostic::new(number, format!("{what} is outside a statement"))
        .help("write a verb line above this line")
}

pub(crate) fn no_field_error(number: usize) -> Diagnostic {
    Diagnostic::new(number, "a '|' line has no field name above it")
        .help("write a field name on the line above, such as 'file'")
}

/// The word that a line starts with, when it is a verb, a field name or
/// `end`.
fn leading_name(text: &str) -> Option<(&'static str, &str)> {
    let len = text
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (word, after) = text.split_at(len);
    let name = known(&VERBS, word)
        .or_else(|| known(&FIELD_NAMES, word))
        .or_else(|| known(&["end"], word))?;
    Some((name, after))
}

/// Error 8, or a more exact error, for a line of no known kind. A line of
/// the brace notation gets error 3, and text after a name gets error 4.
pub(crate) fn unknown_line(number: usize, text: &str) -> Diagnostic {
    if text.starts_with('}') {
        return brace_error(number);
    }
    if let Some((name, after)) = leading_name(text)
        && !after.is_empty()
    {
        if after.trim_start().starts_with('{') {
            return brace_error(number);
        }
        return text_after_error(number, name, after);
    }
    if let Some(error) = hint(number, text) {
        return error;
    }
    let mut error = Diagnostic::new(
        number,
        "expected a verb, a field name, a '|' line, or 'end'",
    )
    .label("found this line")
    .with_form(Help::Verbs);
    let lower = text.to_ascii_lowercase();
    if lower != text && (known(&VERBS, &lower).is_some() || known(&FIELD_NAMES, &lower).is_some()) {
        error = error.help(format!("write '{lower}' in lowercase"));
    }
    error
}

/// A line of the old brace notation that opens a statement, as in `replace {`,
/// and the end of that statement. The error shows the same statement in
/// the pipe notation when the statement has the canonical brace layout.
pub(crate) fn brace_statement(lines: &[&str], index: usize) -> Option<(Diagnostic, usize)> {
    let head = lines[index].trim();
    let len = head
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(head.len());
    let verb = known(&VERBS, &head[..len])?;
    let after = head[len..].trim();
    if !after.starts_with('{') {
        return None;
    }
    let base = indent_of(lines[index]);
    let mut end = index + 1;
    while end < lines.len() {
        let closes = lines[end].trim() == "}" && indent_of(lines[end]) <= base;
        end += 1;
        if closes {
            break;
        }
    }
    let mut error = brace_error(index + 1).note("a program ends with an 'end' line");
    if after == "{"
        && let Some(fields) = brace_fields(&lines[index + 1..end], base)
    {
        let mut shown = vec![verb.to_string()];
        for (name, values) in fields {
            shown.push(format!("  {name}"));
            for value in values {
                shown.push(format!(
                    "    |{}{value}",
                    if value.is_empty() { "" } else { " " }
                ));
            }
        }
        error = error.help("write").help_lines(shown);
    }
    Some((error, end))
}

fn indent_of(raw: &str) -> usize {
    raw.len() - raw.trim_start().len()
}

type Fields = Vec<(&'static str, Vec<String>)>;

/// The fields of a brace statement, in the pipe notation. `None` when a
/// line has no known shape.
fn brace_fields(lines: &[&str], base: usize) -> Option<Fields> {
    let mut fields: Fields = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let raw = lines[at];
        at += 1;
        let text = raw.trim();
        if text.is_empty() {
            continue;
        }
        if text == "}" && indent_of(raw) <= base {
            break;
        }
        let (word, after) = text.split_once(" {")?;
        let name = known(&FIELD_NAMES, word)?;
        if !after.is_empty() {
            let value = after.strip_suffix(" }")?;
            fields.push((
                name,
                vec![value.strip_prefix(' ').unwrap_or(value).to_string()],
            ));
            continue;
        }
        let indent = indent_of(raw);
        let mut close = at;
        while close < lines.len()
            && !(lines[close].trim() == "}" && indent_of(lines[close]) == indent)
        {
            close += 1;
        }
        if close == lines.len() {
            return None;
        }
        if name == "to" {
            for (position, (inner, values)) in brace_fields(&lines[at..close], indent)?
                .into_iter()
                .enumerate()
            {
                fields.push((if position == 0 { "to" } else { inner }, values));
            }
        } else {
            let margin = " ".repeat(indent + 2);
            let mut values = Vec::new();
            for line in &lines[at..close] {
                values.push(
                    line.strip_prefix(margin.as_str())
                        .unwrap_or(line.trim_start())
                        .to_string(),
                );
            }
            fields.push((name, values));
        }
        at = close + 1;
    }
    Some(fields)
}

fn json_or_shell_error(number: usize, text: &str) -> Option<Diagnostic> {
    if text.starts_with('[') || (text.starts_with('{') && text.len() > 1) {
        return Some(
            Diagnostic::new(number, "this is JSON, not a program")
                .help("write statements such as `delete`, then one field on each line"),
        );
    }
    let first = text.split_whitespace().next()?;
    let single_word = first.len() == text.len();
    let heredoc_delimiter = single_word
        && first.len() >= 2
        && first.chars().all(|letter| letter.is_ascii_uppercase())
        && known(&VERBS, &first.to_ascii_lowercase()).is_none();
    if first.eq_ignore_ascii_case("tx") || heredoc_delimiter {
        return Some(
            Diagnostic::new(number, "this is a shell line, not a statement")
                .help("send only the program on stdin"),
        );
    }
    None
}

/// A line that is none of the kinds, with a known meaning.
fn hint(number: usize, text: &str) -> Option<Diagnostic> {
    if text.starts_with("```") {
        return Some(
            Diagnostic::new(number, "the program has a markdown fence")
                .help("remove this line; send the program as plain text, with no markdown fence"),
        );
    }
    if let Some(digits) = number_prefix(text) {
        return Some(line_number_error(number, digits));
    }
    if starts_comment(text) {
        return Some(comment_error(number));
    }
    if let Some(error) = json_or_shell_error(number, text) {
        return Some(error);
    }
    verb_error(number, text)
}

/// A word that is no verb but has a known meaning.
fn verb_error(number: usize, text: &str) -> Option<Diagnostic> {
    let shown = text.split_whitespace().next()?;
    let word = shown.to_ascii_lowercase();
    if word == "each" {
        return Some(each_error(number));
    }
    let unknown = Diagnostic::new(number, format!("unknown verb `{word}`")).at(shown);
    let error = match word.as_str() {
        "append" => unknown
            .help("write an insert at the end of the file")
            .help_lines(INSERT_END),
        "prepend" => unknown
            .help("write an insert at the start of the file")
            .help_lines(INSERT_START),
        "add" => unknown
            .help("write an insert; `after last line` adds at the end of the file")
            .help_lines(INSERT_END),
        "remove" | "rm" | "del" => unknown.help("write").help_lines(["delete"]),
        "change" | "edit" | "update" | "set" => unknown.help("write").help_lines(["replace"]),
        "substitute" => unknown
            .help("write a sub to change text in files")
            .help_lines(SUB_FORM),
        "rename" => unknown
            .note("the notation cannot rename a file")
            .help("write a sub to change text in files")
            .help_lines(SUB_FORM),
        "copy" | "new" | "write" => unknown.label("no such verb").with_form(Help::Verbs),
        "find" | "peek" | "commit" | "undo" | "diff" | "status" => Diagnostic::new(
            number,
            format!("`{word}` is a tx command, not a verb of a program"),
        )
        .at(shown)
        .help(format!("run `tx {word}` outside the program")),
        _ => return None,
    };
    Some(error)
}

pub(crate) fn block_kind_missing(number: usize) -> Diagnostic {
    Diagnostic::new(number, "a block has no kind")
        .at("block")
        .help(
            "write one of `block indent`, `block brace`, `block bracket`, `block paren` \
         or `block para`",
        )
}

/// `kind` is a valid kind that a line number followed, as in `block indent 2`.
/// `mark` is the text of the number in the line, with its `:` if it has one.
/// `place` is `before ` or `after ` for a `place` field, or empty.
pub(crate) fn block_number_error(
    number: usize,
    pad: &str,
    place: &str,
    kind: &str,
    mark: &str,
) -> Diagnostic {
    let field = if place.is_empty() { "target" } else { "place" };
    let mut write = field_lines(field, &[format!("{place}block {kind}")]);
    write.extend(field_lines("where", &["TEXT"]));
    let mut shown = Vec::new();
    for line in write {
        shown.push(format!("{pad}{line}"));
    }
    Diagnostic::new(number, "a block has no line number")
        .at(mark)
        .help("write")
        .help_lines(shown)
}

pub(crate) fn unknown_kind_error(number: usize, word: &str) -> Diagnostic {
    Diagnostic::new(number, format!("unknown block kind `{word}`"))
        .at(word)
        .label("not a block kind")
        .note(
            "`indent` takes the lines below that have more indentation, and `brace` takes a \
             `{ }` pair",
        )
        .help(format!(
            "write one of {} after `block`",
            crate::ast::BlockKind::KEYWORDS
        ))
}
