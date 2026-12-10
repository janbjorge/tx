use crate::ast::ParseError;
use crate::diagnose::{
    close_comment_error, comment_error, line_number_error, number_prefix, starts_comment,
};

const TEXT_NAMES: [&str; 5] = ["where", "first", "last", "find", "with"];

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
}

pub(crate) fn classify(number: usize, raw: &str) -> Result<Line, ParseError> {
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
    })
}

fn strip_to(text: &str) -> (bool, &str) {
    let first = text.split_whitespace().next().unwrap_or("");
    if first.eq_ignore_ascii_case("to") {
        return (true, text[first.len()..].trim_start());
    }
    (false, text)
}

fn read_fields(number: usize, rest: &str, to: bool) -> Result<Body, ParseError> {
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
        return text_line(number, head, text, to);
    }
    word_line(number, rest)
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

fn text_line(number: usize, head: &str, text: &str, to: bool) -> Result<Body, ParseError> {
    let (_, lower) = lowered_words(head);
    let names: Vec<&str> = lower.iter().map(String::as_str).collect();
    match names.as_slice() {
        [name] if TEXT_NAMES.contains(name) => Ok(Body::Text {
            name: (*name).to_string(),
            text: text.to_string(),
        }),
        [name, mode @ ("exact" | "regex")] if TEXT_NAMES.contains(name) => Err(ParseError::new(
            number,
            format!("`{name} {mode}|` has no mode word in v0; write `{name}|text`"),
        )),
        [name, quoted, ..] if TEXT_NAMES.contains(name) && quoted.starts_with(['"', '\'']) => {
            Err(quote_error(number, name))
        }
        [before @ .., name] if !before.is_empty() && TEXT_NAMES.contains(name) => {
            let prefix = if to { "to " } else { "" };
            Err(ParseError::new(
                number,
                format!(
                    "write `{prefix}{}` and `{prefix}{name}|{text}` on two lines; \
                     each field has its own line",
                    before.join(" ")
                ),
            ))
        }
        _ => Err(ParseError::new(
            number,
            format!(
                "`{}|` is not a text line; text lines are `where|`, `first|`, `last|`, \
                 `find|` and `with|`, with no space or word before `|`",
                head.trim()
            ),
        )),
    }
}

fn word_line(number: usize, rest: &str) -> Result<Body, ParseError> {
    let (words, lower) = lowered_words(rest);
    if let Some(first) = lower.first() {
        check_separator(number, &words, &lower)?;
        if TEXT_NAMES.contains(&first.as_str()) {
            return Err(missing_bar(number, first, &words));
        }
    }
    Ok(Body::Words { words, lower })
}

fn check_separator(number: usize, words: &[String], lower: &[String]) -> Result<(), ParseError> {
    let first = lower[0].as_str();
    let name = first.trim_end_matches([':', '=']);
    let skip = if name.len() < first.len() {
        1
    } else if matches!(lower.get(1).map(String::as_str), Some(":" | "=")) {
        2
    } else {
        return Ok(());
    };
    if name.is_empty() {
        return Ok(());
    }
    let mut suggestion = name.to_string();
    for word in &words[skip..] {
        suggestion.push(' ');
        suggestion.push_str(word);
    }
    Err(ParseError::new(
        number,
        format!("write `{suggestion}`; a field name has no `:` or `=` after it"),
    ))
}

fn missing_bar(number: usize, name: &str, words: &[String]) -> ParseError {
    let quoted = words
        .get(1)
        .is_some_and(|word| word.starts_with(['"', '\'']));
    if quoted {
        return quote_error(number, name);
    }
    ParseError::new(
        number,
        format!("`{name}` needs a `|` before its text; write `{name}|text`"),
    )
}

fn quote_error(number: usize, name: &str) -> ParseError {
    ParseError::new(
        number,
        format!("{name} \"text\": write `{name}|text`; text has no quotes"),
    )
}
