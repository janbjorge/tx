//! Diagnostics for lines that no valid program holds. Each check reads one
//! line and names the exact text that the agent must write instead.

use crate::ast::Help;
use crate::diagnostic::Diagnostic;
use crate::lines::FIELD_NAMES;
use crate::print::field_lines;
use crate::reference::verb_entry;

const COMMENT_MARKERS: [&str; 4] = ["#", "//", "--", "/*"];
const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const INSERT_END: [&str; 5] = [
    "insert {",
    "  file { PATH }",
    "  place { after last line }",
    "  with { TEXT }",
    "}",
];
const INSERT_START: [&str; 5] = [
    "insert {",
    "  file { PATH }",
    "  place { before first line }",
    "  with { TEXT }",
    "}",
];
const SUB_FORM: [&str; 7] = [
    "sub {",
    "  file { PATH }",
    "  target { all lines }",
    "  find { PATTERN }",
    "  with { TEXT }",
    "  expect { N }",
    "}",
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

/// A `}` that a comment follows, as in `} # done`.
pub(crate) fn close_comment_error(number: usize, text: &str) -> Option<Diagnostic> {
    let rest = text.strip_prefix('}')?.trim_start();
    if !starts_comment(rest) {
        return None;
    }
    Some(
        Diagnostic::new(number, "a `}` line has a comment")
            .at(rest)
            .note("the notation has no comments")
            .help("write")
            .help_lines(["}"]),
    )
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

/// Classify a line at the top level that is not a statement header.
/// A valid header returns `None`.
pub(crate) fn top_level(number: usize, raw: &str) -> Option<Diagnostic> {
    let text = raw.trim();
    if let Some(error) = punctuation_error(number, text) {
        return Some(error);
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
    if let Some(error) = stray_text_error(number, text) {
        return Some(error);
    }
    if let Some(error) = one_line_statement(number, text) {
        return Some(error);
    }
    verb_error(number, text)
}

fn punctuation_error(number: usize, text: &str) -> Option<Diagnostic> {
    if text == "{" {
        return Some(
            Diagnostic::new(number, "`{` is not on the verb line")
                .help("write the verb and `{` on one line, as in `delete {`"),
        );
    }
    if text.starts_with("```") {
        return Some(
            Diagnostic::new(number, "the program has a markdown fence")
                .help("remove this line; send the program as plain text, with no markdown fence"),
        );
    }
    None
}

fn json_or_shell_error(number: usize, text: &str) -> Option<Diagnostic> {
    if text.starts_with('[') || (text.starts_with('{') && text.len() > 1) {
        return Some(
            Diagnostic::new(number, "this is JSON, not a program")
                .help("write statements such as `delete {`"),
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
            Diagnostic::new(number, "this is a shell line, not a statement")
                .help("send only the program on stdin"),
        );
    }
    None
}

fn stray_text_error(number: usize, text: &str) -> Option<Diagnostic> {
    let word_len = text
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let word = text[..word_len].to_ascii_lowercase();
    if !FIELD_NAMES.contains(&word.as_str()) {
        return None;
    }
    let after = &text[word_len..];
    let block_head = (after == " {" || word == "to") && word != "find";
    if after.starts_with('|') || after.starts_with(" { ") || block_head {
        return Some(
            Diagnostic::new(number, "a field is outside a statement")
                .help("put this field before the `}` of its statement"),
        );
    }
    None
}

/// `delete { file { f.txt } target { line } where { x } }`: a verb, a `{`,
/// then more text.
fn one_line_statement(number: usize, text: &str) -> Option<Diagnostic> {
    let rest = text.trim_start_matches(|letter: char| letter.is_ascii_alphabetic());
    let word = text[..text.len() - rest.len()].to_ascii_lowercase();
    let entry = verb_entry(&word)?;
    let after = rest.trim_start().strip_prefix('{')?.trim();
    if after.is_empty() {
        return None;
    }
    Some(
        Diagnostic::new(number, "a statement has more than one field on its line")
            .at(after)
            .help(format!(
                "write `{} {{`, then one field on each line, then `}}`",
                entry.name
            ))
            .with_form(Help::Form(entry.name)),
    )
}

/// A word that is no verb but has a known meaning.
fn verb_error(number: usize, text: &str) -> Option<Diagnostic> {
    let shown = text.split_whitespace().next()?.trim_end_matches('{');
    let word = shown.to_ascii_lowercase();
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
        "remove" | "rm" | "del" => unknown.help("write").help_lines(["delete {"]),
        "change" | "edit" | "update" | "set" => unknown.help("write").help_lines(["replace {"]),
        "substitute" => unknown
            .help("write a sub to change text in files")
            .help_lines(SUB_FORM),
        "rename" => unknown
            .note("the notation cannot rename a file")
            .help("write a sub to change text in files")
            .help_lines(SUB_FORM),
        "copy" | "create" | "new" | "write" => unknown.label("no such verb").with_form(Help::Verbs),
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
