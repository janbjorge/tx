use crate::diagnose::{
    close_comment_error, comment_error, line_number_error, number_prefix, starts_comment,
};
use crate::diagnostic::Diagnostic;

const TEXT_NAMES: [&str; 7] = ["where", "first", "last", "from", "until", "find", "with"];
const TEXT_LINE_HELP: &str = "start the line with `where|`, `first|`, `last|`, `from|`, `until|`, \
                              `find|` or `with|`, with no space or word before the `|`";

#[derive(Debug)]
pub(crate) enum Body {
    Blank,
    Close,
    Words {
        words: Vec<String>,
        lower: Vec<String>,
    },
    Text {
        name: String,
        text: String,
    },
}

/// One program line, read with tolerance for layout. The round trip
/// check in `parse` rejects every layout that is not canonical.
#[derive(Debug)]
pub(crate) struct Line {
    pub number: usize,
    pub to: bool,
    pub body: Body,
    pub shown: String,
    raw: String,
}

impl Line {
    pub fn lower(&self) -> Vec<&str> {
        let mut result = Vec::new();
        if let Body::Words { lower, .. } = &self.body {
            for word in lower {
                result.push(word.as_str());
            }
        }
        result
    }

    pub fn words(&self) -> &[String] {
        match &self.body {
            Body::Words { words, .. } => words,
            _ => &[],
        }
    }

    /// The character span from word `from` to the end of the last word.
    /// The index counts the words of `words()`, so a `to` prefix is skipped.
    pub fn words_span(&self, from: usize) -> Option<(usize, usize)> {
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut start = None;
        for (offset, ch) in self.raw.chars().chain(Some(' ')).enumerate() {
            match (ch.is_whitespace(), start) {
                (false, None) => start = Some(offset),
                (true, Some(begin)) => {
                    spans.push((begin, offset));
                    start = None;
                }
                _ => {}
            }
        }
        let skip = usize::from(self.to);
        let first = spans.get(from + skip)?;
        let last = spans.last()?;
        Some((first.0, last.1 - first.0))
    }
}

pub(crate) fn classify(number: usize, raw: &str) -> Result<Line, Diagnostic> {
    let shown = raw.trim().to_string();
    let trimmed = raw.trim_start();
    let (body, to) = if shown.is_empty() {
        (Body::Blank, false)
    } else if shown == "}" {
        (Body::Close, false)
    } else {
        let (to, rest) = strip_to(trimmed);
        (read_fields(number, rest, to)?, to)
    };
    Ok(Line {
        number,
        to,
        body,
        shown,
        raw: raw.to_string(),
    })
}

fn strip_to(text: &str) -> (bool, &str) {
    let first = text.split_whitespace().next().unwrap_or("");
    if first.eq_ignore_ascii_case("to") {
        return (true, text[first.len()..].trim_start());
    }
    (false, text)
}

fn read_fields(number: usize, rest: &str, to: bool) -> Result<Body, Diagnostic> {
    let first = rest.split_whitespace().next().unwrap_or("");
    if starts_comment(first) {
        return Err(comment_error(number));
    }
    if let Some(error) = close_comment_error(number, rest) {
        return Err(error);
    }
    if let Some(digits) = number_prefix(rest) {
        return Err(line_number_error(number, digits));
    }
    if !first.eq_ignore_ascii_case("file")
        && let Some((head, text)) = rest.split_once('|')
    {
        return text_line(number, rest, head, text, to);
    }
    word_line(number, rest, to)
}

fn lowered_words(text: &str) -> (Vec<String>, Vec<String>) {
    let mut words = Vec::new();
    let mut lower = Vec::new();
    for word in text.split_whitespace() {
        words.push(word.to_string());
        lower.push(word.to_ascii_lowercase());
    }
    (words, lower)
}

fn text_line(
    number: usize,
    rest: &str,
    head: &str,
    text: &str,
    to: bool,
) -> Result<Body, Diagnostic> {
    let (_, lower) = lowered_words(head);
    let names: Vec<&str> = lower.iter().map(String::as_str).collect();
    let prefix = if to { "to " } else { "" };
    match names.as_slice() {
        [name] if TEXT_NAMES.contains(name) => Ok(Body::Text {
            name: (*name).to_string(),
            text: text.to_string(),
        }),
        [name, mode @ ("exact" | "regex")] if TEXT_NAMES.contains(name) => Err(Diagnostic::new(
            number,
            format!("`{name} {mode}|` has a mode word"),
        )
        .at(*mode)
        .note("the notation has no mode words")
        .help("write")
        .help_lines([format!("  {prefix}{name}|{text}")])),
        [name, quoted, ..] if TEXT_NAMES.contains(name) && quoted.starts_with(['"', '\'']) => {
            Err(quote_error(number, prefix, name, after_first_word(rest)))
        }
        [before @ .., name] if !before.is_empty() && TEXT_NAMES.contains(name) => {
            Err(split_error(number, rest, head, text, prefix))
        }
        _ => Err(
            Diagnostic::new(number, format!("`{}|` is not a text line", head.trim()))
                .at(head.trim())
                .help(TEXT_LINE_HELP),
        ),
    }
}

/// A line that holds a field name and a text line, as in `line where|x`.
fn split_error(number: usize, rest: &str, head: &str, text: &str, prefix: &str) -> Diagnostic {
    let (_, lower) = lowered_words(head);
    let Some((name, before)) = lower.split_last() else {
        return Diagnostic::new(number, "a text line has no name");
    };
    let trimmed = head.trim_end();
    let last_word = trimmed.split_whitespace().last().unwrap_or("");
    let start = trimmed.len() - last_word.len();
    Diagnostic::new(number, "each field has its own line")
        .at(&rest[start..])
        .help("write")
        .help_lines([
            format!("  {prefix}{}", before.join(" ")),
            format!("  {prefix}{name}|{text}"),
        ])
}

fn word_line(number: usize, rest: &str, to: bool) -> Result<Body, Diagnostic> {
    let (words, lower) = lowered_words(rest);
    if let Some(first) = lower.first() {
        check_separator(number, to, &words, &lower)?;
        if TEXT_NAMES.contains(&first.as_str()) {
            return Err(missing_bar(number, to, first, rest));
        }
    }
    Ok(Body::Words { words, lower })
}

fn check_separator(
    number: usize,
    to: bool,
    words: &[String],
    lower: &[String],
) -> Result<(), Diagnostic> {
    let first = lower[0].as_str();
    let name = first.trim_end_matches([':', '=']);
    let (skip, separator) = if name.len() < first.len() {
        (1, &first[name.len()..])
    } else if matches!(lower.get(1).map(String::as_str), Some(":" | "=")) {
        (2, lower[1].as_str())
    } else {
        return Ok(());
    };
    if name.is_empty() {
        return Ok(());
    }
    let prefix = if to { "to " } else { "" };
    let mut suggestion = name.to_string();
    for word in &words[skip..] {
        suggestion.push(' ');
        suggestion.push_str(word);
    }
    Err(
        Diagnostic::new(number, "a field name has no `:` or `=` after it")
            .at(separator)
            .help("write")
            .help_lines([format!("  {prefix}{suggestion}")]),
    )
}

fn missing_bar(number: usize, to: bool, name: &str, rest: &str) -> Diagnostic {
    let prefix = if to { "to " } else { "" };
    let after = after_first_word(rest);
    if after.starts_with(['"', '\'']) {
        return quote_error(number, prefix, name, after);
    }
    let text = if after.is_empty() { "TEXT" } else { after };
    Diagnostic::new(number, format!("`{name}` has no `|` before its text"))
        .at(rest.split_whitespace().next().unwrap_or(name))
        .help("write")
        .help_lines([format!("  {prefix}{name}|{text}")])
}

fn quote_error(number: usize, prefix: &str, name: &str, quoted: &str) -> Diagnostic {
    let bare = unquote(quoted);
    Diagnostic::new(number, "text has no quotes")
        .at(quoted)
        .help("write")
        .help_lines([format!("  {prefix}{name}|{bare}")])
}

fn after_first_word(rest: &str) -> &str {
    let trimmed = rest.trim_start();
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    trimmed[end..].trim()
}

fn unquote(text: &str) -> &str {
    let Some(quote) = text.chars().next().filter(|ch| matches!(ch, '"' | '\'')) else {
        return text;
    };
    let inner = &text[1..];
    inner.strip_suffix(quote).unwrap_or(inner)
}
