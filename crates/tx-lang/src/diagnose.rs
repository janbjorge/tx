//! Messages for lines that no valid program holds. Each check reads one
//! line and names the exact text that the agent must write instead.

use crate::ast::{Help, ParseError};
use crate::lines::Line;
use crate::parse::is_header;
use crate::reference::verb_entry;

const COMMENT_MARKERS: [&str; 4] = ["#", "//", "--", "/*"];
const TEXT_PREFIXES: [&str; 5] = ["where|", "first|", "last|", "find|", "with|"];
const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];

pub(crate) fn starts_comment(text: &str) -> bool {
    for marker in COMMENT_MARKERS {
        if text.starts_with(marker) {
            return true;
        }
    }
    false
}

pub(crate) fn comment_error(number: usize) -> ParseError {
    ParseError::new(
        number,
        "the notation has no comments; remove this line and give the reason with \
         `tx exec --intent TEXT`",
    )
}

/// A `}` that a comment follows, as in `} # done`.
pub(crate) fn close_comment_error(number: usize, text: &str) -> Option<ParseError> {
    let rest = text.strip_prefix('}')?;
    if !starts_comment(rest.trim_start()) {
        return None;
    }
    Some(ParseError::new(
        number,
        "write `}` alone on its line; the notation has no comments",
    ))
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

pub(crate) fn line_number_error(number: usize, digits: &str) -> ParseError {
    ParseError::new(
        number,
        format!(
            "remove the `{digits}|` line numbers; they come from a read and are not part of \
             a program"
        ),
    )
}

/// Classify a line at the top level that is not a statement header.
/// A valid header returns `None`.
pub(crate) fn top_level(number: usize, raw: &str) -> Option<ParseError> {
    let text = raw.trim();
    if let Some(message) = punctuation_message(text) {
        return Some(ParseError::new(number, message));
    }
    if let Some(digits) = number_prefix(text) {
        return Some(line_number_error(number, digits));
    }
    if starts_comment(text) {
        return Some(comment_error(number));
    }
    if let Some(message) = json_or_shell_message(text) {
        return Some(ParseError::new(number, message));
    }
    if let Some(message) = stray_text_message(text) {
        return Some(ParseError::new(number, message));
    }
    if let Some(error) = one_line_statement(number, text) {
        return Some(error);
    }
    verb_message(text).map(|message| ParseError::new(number, message))
}

fn punctuation_message(text: &str) -> Option<String> {
    if text == "{" {
        return Some(
            "`{` goes on the verb line; write `VERB {`, for example `delete {`".to_string(),
        );
    }
    if text.starts_with("```") {
        return Some(
            "remove this ``` line; send the program as plain text, with no markdown fence"
                .to_string(),
        );
    }
    None
}

fn json_or_shell_message(text: &str) -> Option<String> {
    if text.starts_with('[') || (text.starts_with('{') && text.len() > 1) {
        return Some(
            "this is JSON, not a program; write statements such as `delete {`. \
             JSON ops go to `tx batch`"
                .to_string(),
        );
    }
    let first = text.split_whitespace().next()?;
    let single_word = first.len() == text.len();
    let heredoc_delimiter = single_word
        && first.len() >= 2
        && first.chars().all(|letter| letter.is_ascii_uppercase())
        && verb_entry(&first.to_ascii_lowercase()).is_none();
    if first.eq_ignore_ascii_case("tx") || heredoc_delimiter {
        return Some(
            "this is a shell line, not a statement; send only the program on stdin".to_string(),
        );
    }
    None
}

fn stray_text_message(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?;
    let body = if first.eq_ignore_ascii_case("to") {
        text[first.len()..].trim_start()
    } else {
        text
    };
    let lower = body.to_ascii_lowercase();
    for prefix in TEXT_PREFIXES {
        if lower.starts_with(prefix) {
            return Some(format!(
                "`{text}` is outside a statement; put it before the `}}` of its statement"
            ));
        }
    }
    None
}

/// `delete { file f.txt line where|x }`: a verb, a `{`, then more text.
fn one_line_statement(number: usize, text: &str) -> Option<ParseError> {
    let rest = text.trim_start_matches(|letter: char| letter.is_ascii_alphabetic());
    let word = text[..text.len() - rest.len()].to_ascii_lowercase();
    let entry = verb_entry(&word)?;
    let after = rest.trim_start().strip_prefix('{')?;
    if after.trim().is_empty() {
        return None;
    }
    Some(
        ParseError::new(
            number,
            format!(
                "write each field on its own line: `{} {{`, then one field on each line, \
                 then `}}`",
                entry.name
            ),
        )
        .with_help(Help::Form(entry.name)),
    )
}

/// A word that is no verb but has a known meaning.
fn verb_message(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?;
    let word = first.trim_end_matches('{').to_ascii_lowercase();
    let message = match word.as_str() {
        "append" => {
            format!("unknown verb `{word}`; write `insert {{` with the place `after last line`")
        }
        "prepend" => {
            format!("unknown verb `{word}`; write `insert {{` with the place `before first line`")
        }
        "add" => format!("unknown verb `{word}`; write `insert {{`"),
        "remove" | "rm" | "del" => format!("unknown verb `{word}`; write `delete {{`"),
        "change" | "edit" | "update" | "set" => {
            format!("unknown verb `{word}`; write `replace {{`")
        }
        "substitute" | "rename" => format!(
            "unknown verb `{word}`; write `sub {{` to change text in files. \
             The notation cannot rename a file"
        ),
        "copy" | "create" | "new" | "write" => format!(
            "unknown verb `{word}`; the notation has no such verb. \
             The verbs are replace, delete, insert, move, and sub"
        ),
        "find" | "peek" | "commit" | "undo" | "diff" | "status" => {
            format!("`{word}` is a tx command, not a verb of a program; run `tx {word}`")
        }
        _ => return None,
    };
    Some(message)
}

/// Check the path words of a `file` line or a `to file` line.
pub(crate) fn check_path_words(line: &Line, verb: &str) -> Result<(), ParseError> {
    let words = &line.words()[1..];
    let prefix = if line.to { "to " } else { "" };
    if words.len() > 1 && verb != "sub" {
        return Err(ParseError::new(
            line.number,
            "file takes one path, and a path cannot contain a space; several paths are valid \
             only in sub with `all lines`",
        ));
    }
    let mut quoted = false;
    let mut plain = Vec::new();
    for word in words {
        if word.starts_with(['"', '\'']) || word.ends_with(['"', '\'']) {
            quoted = true;
        }
        let bare: String = word
            .chars()
            .filter(|letter| !matches!(letter, '"' | '\''))
            .collect();
        if !bare.is_empty() {
            plain.push(bare);
        }
    }
    if quoted && !plain.is_empty() {
        return Err(ParseError::new(
            line.number,
            format!(
                "a path has no quotes; write `{prefix}file {}`",
                plain.join(" ")
            ),
        ));
    }
    Ok(())
}

pub(crate) fn block_kind_missing(number: usize) -> ParseError {
    ParseError::new(
        number,
        "block needs a kind; write `block indent`, `block brace`, `block bracket`, \
         `block paren` or `block para`",
    )
}

/// `kind` is a valid kind that a line number followed, as in `block indent 2`.
pub(crate) fn block_number_error(line: &Line, kind: &str) -> ParseError {
    let prefix = if line.to { "to " } else { "" };
    let lower = line.lower();
    let place = match lower.first() {
        Some(&"before") => "before ",
        Some(&"after") => "after ",
        _ => "",
    };
    ParseError::new(
        line.number,
        format!(
            "a block has no line number; write `{prefix}{place}block {kind}`, then \
             `{prefix}where|TEXT` on the next line"
        ),
    )
}

pub(crate) fn unknown_kind_message(word: &str) -> String {
    format!(
        "unknown block kind `{word}`; write {}. `indent` takes the lines below that have more \
         indentation, and `brace` takes a `{{ }}` pair",
        crate::ast::BlockKind::KEYWORDS
    )
}

/// True when a field line inside a statement lacks exactly two spaces.
/// A numbered or a comment line has its own message, so it does not count.
pub(crate) fn has_bad_field_indent(source: &str, errors: &[ParseError]) -> bool {
    let mut inside = false;
    for (index, raw) in source.split('\n').enumerate() {
        let text = raw.trim();
        if number_prefix(text).is_some() || starts_comment(text) {
            continue;
        }
        if is_header(raw) {
            inside = true;
            continue;
        }
        if !inside || text.is_empty() {
            continue;
        }
        if text == "}" || raw.starts_with('}') {
            inside = false;
            continue;
        }
        if carries_error(errors, index + 1) {
            continue;
        }
        let Some(rest) = raw.strip_prefix("  ") else {
            return true;
        };
        if rest.chars().next().is_some_and(char::is_whitespace) {
            return true;
        }
    }
    false
}

fn carries_error(errors: &[ParseError], number: usize) -> bool {
    for error in errors {
        if error.line == number {
            return true;
        }
    }
    false
}

pub(crate) fn second_file_message(verb: &str) -> &'static str {
    match verb {
        "move" => "a statement has one `file` line; the destination of a move is `to file PATH`",
        "sub" => {
            "a statement has one `file` line; write the paths on that line, as in \
             `file a.py b.py`"
        }
        _ => "a statement has one `file` line; write one statement for each file",
    }
}
