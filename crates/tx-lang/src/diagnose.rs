//! Diagnostics for lines that no valid program holds. Each check reads one
//! line and names the exact text that the agent must write instead.

use crate::ast::Help;
use crate::diagnostic::Diagnostic;
use crate::lines::Line;
use crate::parse::is_header;
use crate::reference::verb_entry;

const COMMENT_MARKERS: [&str; 4] = ["#", "//", "--", "/*"];
const TEXT_PREFIXES: [&str; 7] = [
    "where|", "first|", "last|", "from|", "until|", "find|", "with|",
];
const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const INSERT_END: [&str; 5] = [
    "insert {",
    "  file PATH",
    "  after last line",
    "  with|TEXT",
    "}",
];
const INSERT_START: [&str; 5] = [
    "insert {",
    "  file PATH",
    "  before first line",
    "  with|TEXT",
    "}",
];
const SUB_FORM: [&str; 7] = [
    "sub {",
    "  file PATH",
    "  all lines",
    "  find|PATTERN",
    "  with|TEXT",
    "  expect N",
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
                .note("JSON ops go to `tx batch`")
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
    let first = text.split_whitespace().next()?;
    let body = if first.eq_ignore_ascii_case("to") {
        text[first.len()..].trim_start()
    } else {
        text
    };
    let lower = body.to_ascii_lowercase();
    for prefix in TEXT_PREFIXES {
        if lower.starts_with(prefix) {
            return Some(
                Diagnostic::new(number, "a text line is outside a statement")
                    .help("put this line before the `}` of its statement"),
            );
        }
    }
    None
}

/// `delete { file f.txt line where|x }`: a verb, a `{`, then more text.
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

/// Check the path words of a `file` line or a `to file` line.
pub(crate) fn check_path_words(line: &Line, verb: &str) -> Result<(), Diagnostic> {
    let words = &line.words()[1..];
    let prefix = if line.to { "to " } else { "" };
    if words.len() > 1 && verb != "sub" {
        let mut error = Diagnostic::new(line.number, "a file line has more than one path")
            .label("only `sub` with `all lines` takes several paths")
            .note("a path cannot contain a space")
            .help("write one statement for each path");
        if let Some((start, len)) = line.words_span(2) {
            error = error.span(start, len);
        }
        return Err(error);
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
        let mut error = Diagnostic::new(line.number, "a path has no quotes")
            .help("write")
            .help_lines([format!("  {prefix}file {}", plain.join(" "))]);
        if let Some((start, len)) = line.words_span(1) {
            error = error.span(start, len);
        }
        return Err(error);
    }
    Ok(())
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
pub(crate) fn block_number_error(line: &Line, kind: &str, mark: &str) -> Diagnostic {
    let prefix = if line.to { "to " } else { "" };
    let lower = line.lower();
    let place = match lower.first() {
        Some(&"before") => "before ",
        Some(&"after") => "after ",
        _ => "",
    };
    Diagnostic::new(line.number, "a block has no line number")
        .at(mark)
        .help("write")
        .help_lines([
            format!("  {prefix}{place}block {kind}"),
            format!("  {prefix}where|TEXT"),
        ])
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

/// True when a field line inside a statement lacks exactly two spaces.
/// A numbered or a comment line has its own message, so it does not count.
pub(crate) fn has_bad_field_indent(source: &str, errors: &[Diagnostic]) -> bool {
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

fn carries_error(errors: &[Diagnostic], number: usize) -> bool {
    for error in errors {
        if error.line == number {
            return true;
        }
    }
    false
}

pub(crate) fn second_file_error(line: &Line, verb: &str) -> Diagnostic {
    let error = Diagnostic::new(line.number, "a statement has a second `file` line");
    match verb {
        "move" => {
            let paths = line.words().get(1..).unwrap_or(&[]).join(" ");
            let path = if paths.is_empty() { "PATH" } else { &paths };
            error
                .note("the destination of a move is `to file PATH`")
                .help("write")
                .help_lines([format!("  to file {path}")])
        }
        "sub" => error.help("write all paths on the first `file` line, as in `file a.py b.py`"),
        _ => error.help("write one statement for each file"),
    }
}
