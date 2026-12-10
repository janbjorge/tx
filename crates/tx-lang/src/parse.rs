use std::str::FromStr;

use crate::ast::{
    BlockKind, FileRef, Help, ParseError, ParseFailure, Place, Program, Scope, Statement, Target,
    Verb,
};
use crate::diagnose::{
    block_kind_missing, block_number_error, check_path_words, has_bad_field_indent,
    second_file_message, top_level, unknown_kind_message,
};
use crate::lines::{Body, Line, classify};
use crate::reference::{verb_entry, verb_list};

const LINES_HINT: &str = "; `lines N..N` needs `first|TEXT` and `last|TEXT` from the first and \
                          the last line of the span";
const WHERE_HINT: &str = "; `where|TEXT` names the text that the line contains";
const LAYOUT_MESSAGE: &str = "the layout is not canonical. tx read your program as the program \
                              below. It has two spaces before each field, lowercase words, single \
                              spaces, and one empty line between statements. Send it:";
const TARGETS: &str = "`lines N..N`, `line` or `block KIND`";
const EACH_HINT: &str = "`each` is not in v0; write one statement for each target";

/// Read a program. The text must equal the canonical print of the result.
/// The parser reports one error for each bad statement.
pub fn parse(source: &str) -> Result<Program, ParseFailure> {
    if let Err(error) = check_line_ends(source) {
        return Err(ParseFailure {
            errors: vec![error],
            layout_note: false,
        });
    }
    let mut lines: Vec<&str> = source.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut parser = Parser {
        lines,
        index: 0,
        verb: "",
        open_line: 1,
    };
    let mut statements = Vec::new();
    let mut errors = Vec::new();
    while parser.skip_blank() {
        let start = parser.index;
        match parser.statement() {
            Ok(statement) => statements.push(statement),
            Err(error) => {
                errors.push(error);
                parser.recover(start);
            }
        }
    }
    if errors.is_empty() && statements.is_empty() {
        errors.push(ParseError::new(
            1,
            "empty program; write one or more statements",
        ));
    }
    if !errors.is_empty() {
        return Err(ParseFailure {
            layout_note: has_bad_field_indent(source, &errors),
            errors,
        });
    }
    let program = Program { statements };
    if let Err(error) = check_canonical(source, &program) {
        return Err(ParseFailure {
            errors: vec![error],
            layout_note: false,
        });
    }
    Ok(program)
}

fn check_line_ends(source: &str) -> Result<(), ParseError> {
    for (index, line) in source.split('\n').enumerate() {
        if line.contains('\r') {
            return Err(ParseError::new(
                index + 1,
                "carriage return found; end each line with LF, not CRLF",
            ));
        }
    }
    Ok(())
}

/// The error carries the canonical print, so the agent can send it back.
fn check_canonical(source: &str, program: &Program) -> Result<(), ParseError> {
    let printed = program.to_string();
    let expected: Vec<&str> = printed.split('\n').collect();
    let actual: Vec<&str> = source.split('\n').collect();
    for index in 0..expected.len().max(actual.len()) {
        let (want, found) = (expected.get(index).copied(), actual.get(index).copied());
        if want == found {
            continue;
        }
        let number = if want.is_none() {
            index
        } else {
            (index + 1).min(actual.len())
        };
        let corrected = printed.strip_suffix('\n').unwrap_or(&printed);
        return Err(
            ParseError::new(number, format!("{LAYOUT_MESSAGE}\n{corrected}")).with_help(Help::None),
        );
    }
    Ok(())
}

/// A header is a line that starts at column 0 and ends with `{`. A lone `{`
/// is the stray brace of a header that was split over two lines.
pub(crate) fn is_header(raw: &str) -> bool {
    let starts_flush = raw.chars().next().is_some_and(|ch| !ch.is_whitespace());
    starts_flush && raw.trim_end().ends_with('{') && raw.trim_end() != "{"
}

struct Parser<'source> {
    lines: Vec<&'source str>,
    index: usize,
    verb: &'static str,
    open_line: usize,
}

impl Parser<'_> {
    fn skip_blank(&mut self) -> bool {
        while let Some(raw) = self.lines.get(self.index) {
            if !raw.trim().is_empty() {
                return true;
            }
            self.index += 1;
        }
        false
    }

    /// Move the cursor to the start of the next statement after an error.
    /// `start` is the index of the header of the statement that failed.
    fn recover(&mut self, start: usize) {
        let raised = self.lines[self.index - 1];
        if raised.trim() == "}" {
            return;
        }
        // A header inside a statement means that the close line is missing.
        if self.index - 1 > start && is_header(raised) {
            self.index -= 1;
            return;
        }
        while let Some(raw) = self.lines.get(self.index) {
            if raw.trim() == "}" {
                self.index += 1;
                return;
            }
            if is_header(raw) {
                return;
            }
            self.index += 1;
        }
    }

    fn next_line(&mut self) -> Result<Line, ParseError> {
        let Some(raw) = self.lines.get(self.index) else {
            return Err(ParseError::new(
                self.open_line,
                format!(
                    "{} statement has no closing `}}`; write `}}` after its last line",
                    self.verb
                ),
            ));
        };
        self.index += 1;
        classify(self.index, raw)
    }

    fn unexpected(&self, line: &Line, wanted: &str) -> ParseError {
        let first = line.lower().first().copied().unwrap_or("");
        let message = match &line.body {
            Body::Blank if wanted == "`}`" => format!(
                "{} statement has no closing `}}`; write `}}` before this empty line",
                self.verb
            ),
            Body::Blank if wanted.ends_with("`}`") => format!(
                "empty line inside a statement; write `}}` to close {}, or `with|` for an empty text line",
                self.verb
            ),
            Body::Blank => "empty line inside a statement; remove it".to_string(),
            _ if line.to && self.verb != "move" => {
                "`to` lines are valid only in move; remove this line".to_string()
            }
            _ if first == "file" => second_file_message(self.verb).to_string(),
            _ if first == "each" => EACH_HINT.to_string(),
            _ if first == "expect" && self.verb != "sub" => {
                "expect is valid only in sub; remove this line".to_string()
            }
            Body::Words { .. } if line.shown.ends_with('{') => {
                "a statement cannot contain a statement; write `}` to close the open one first"
                    .to_string()
            }
            Body::Text { name, .. }
                if name == "with" && !matches!(self.verb, "replace" | "insert" | "sub") =>
            {
                format!("{} has no with| line; remove it", self.verb)
            }
            _ => format!("expected {wanted}, found `{}`", line.shown),
        };
        ParseError::new(line.number, message)
    }

    /// Append `hint` to an `expected` message. Other messages say more.
    fn unexpected_with(&self, line: &Line, wanted: &str, hint: &str) -> ParseError {
        let mut error = self.unexpected(line, wanted);
        if error.message.starts_with("expected ") {
            error.message.push_str(hint);
        }
        error
    }

    fn statement(&mut self) -> Result<Statement, ParseError> {
        let number = self.index + 1;
        let raw = self.lines[self.index];
        self.index += 1;
        self.verb = header_verb(number, raw)?;
        self.open_line = number;
        match self.body(number) {
            Ok(statement) => Ok(statement),
            Err(error) => Err(error.with_help(Help::Form(self.verb))),
        }
    }

    fn body(&mut self, number: usize) -> Result<Statement, ParseError> {
        let line = self.next_line()?;
        let files = self.files(&line)?;
        let verb = match self.verb {
            "replace" => self.replace(files)?,
            "delete" => self.delete(files)?,
            "insert" => self.insert(files)?,
            "move" => self.move_verb(files)?,
            _ => self.sub(files)?,
        };
        Ok(Statement { line: number, verb })
    }

    fn files(&self, line: &Line) -> Result<Vec<FileRef>, ParseError> {
        if line.to || line.lower().first() != Some(&"file") {
            return Err(self.unexpected(line, "`file PATH`"));
        }
        check_path_words(line, self.verb)?;
        let mut files = Vec::new();
        for word in &line.words()[1..] {
            files.push(file_ref(line.number, word)?);
        }
        if files.is_empty() {
            return Err(ParseError::new(
                line.number,
                "file needs a path; write `file src/a.py`",
            ));
        }
        Ok(files)
    }

    fn replace(&mut self, mut files: Vec<FileRef>) -> Result<Verb, ParseError> {
        let file_line = self.index;
        let file = files.remove(0);
        let target = self.read_target(false)?;
        check_version(file_line, &file, is_lines(&target))?;
        let with = self.with_lines()?;
        Ok(Verb::Replace { file, target, with })
    }

    fn delete(&mut self, mut files: Vec<FileRef>) -> Result<Verb, ParseError> {
        let file_line = self.index;
        let file = files.remove(0);
        let target = self.read_target(false)?;
        check_version(file_line, &file, is_lines(&target))?;
        self.close()?;
        Ok(Verb::Delete { file, target })
    }

    fn insert(&mut self, mut files: Vec<FileRef>) -> Result<Verb, ParseError> {
        let file_line = self.index;
        let file = files.remove(0);
        let place = self.read_place(false)?;
        check_version(file_line, &file, place_is_lines(&place))?;
        let with = self.with_lines()?;
        Ok(Verb::Insert { file, place, with })
    }

    fn move_verb(&mut self, mut files: Vec<FileRef>) -> Result<Verb, ParseError> {
        let file_line = self.index;
        let file = files.remove(0);
        let target = self.read_target(false)?;
        check_version(file_line, &file, is_lines(&target))?;
        let line = self.next_line()?;
        if line.to && line.lower().first() == Some(&"file") {
            check_path_words(&line, self.verb)?;
        }
        let (true, Some(&"file"), [_, path]) = (line.to, line.lower().first(), line.words()) else {
            return Err(self.unexpected(&line, "`to file PATH`"));
        };
        let to_file = file_ref(line.number, path)?;
        let to_place = self.read_place(true)?;
        check_version(line.number, &to_file, place_is_lines(&to_place))?;
        self.close()?;
        Ok(Verb::Move {
            file,
            target,
            to_file,
            to_place,
        })
    }

    fn sub(&mut self, files: Vec<FileRef>) -> Result<Verb, ParseError> {
        let file_line = self.index;
        let scope = self.read_scope()?;
        let needs_version = matches!(&scope, Scope::Target(target) if is_lines(target));
        if matches!(scope, Scope::Target(_)) && files.len() > 1 {
            return Err(ParseError::new(
                file_line,
                "several paths are valid only with `all lines`; write one path",
            ));
        }
        for file in &files {
            check_version(file_line, file, needs_version)?;
        }
        let find = self.text("find", false)?;
        let with = self.sub_with()?;
        let expect = self.expect_line()?;
        self.close()?;
        Ok(Verb::Sub {
            files,
            scope,
            find,
            with,
            expect,
        })
    }

    fn sub_with(&mut self) -> Result<String, ParseError> {
        let line = self.next_line()?;
        match line.body {
            Body::Text { ref name, ref text } if name == "with" && !line.to => Ok(text.clone()),
            _ => Err(self.unexpected(&line, "`with|text`")),
        }
    }

    fn expect_line(&mut self) -> Result<usize, ParseError> {
        let line = self.next_line()?;
        match (&line.body, line.lower().as_slice()) {
            (Body::Close, _) => Err(ParseError::new(
                line.number,
                "sub has no expect; write expect and the number of substitutions",
            )),
            (Body::Text { name, .. }, _) if name == "with" => Err(ParseError::new(
                line.number,
                "sub takes exactly one with| line; remove this one",
            )),
            (Body::Words { .. }, ["expect", "any"]) if !line.to => Err(ParseError::new(
                line.number,
                "`expect any` is not in v0; write `expect N` with the exact count",
            )),
            (Body::Words { .. }, ["expect", count]) if !line.to => {
                whole_number(line.number, count, "expect N")
            }
            _ => Err(self.unexpected(&line, "`expect N`")),
        }
    }

    fn close(&mut self) -> Result<(), ParseError> {
        let line = self.next_line()?;
        if matches!(line.body, Body::Close) {
            return Ok(());
        }
        Err(self.unexpected(&line, "`}`"))
    }

    fn with_lines(&mut self) -> Result<Vec<String>, ParseError> {
        let mut texts = Vec::new();
        loop {
            let line = self.next_line()?;
            match &line.body {
                Body::Text { name, text } if name == "with" && !line.to => texts.push(text.clone()),
                Body::Close if texts.is_empty() => {
                    return Err(ParseError::new(
                        line.number,
                        format!("{} needs one or more with| lines", self.verb),
                    ));
                }
                Body::Close => return Ok(texts),
                _ => {
                    let wanted = if texts.is_empty() {
                        "`with|text`"
                    } else {
                        "`with|text` or `}`"
                    };
                    return Err(self.unexpected(&line, wanted));
                }
            }
        }
    }

    /// `to` is true for the destination of a `move`, where each line has a
    /// `to ` prefix.
    fn text(&mut self, name: &str, to: bool) -> Result<String, ParseError> {
        self.text_with_hint(name, to, "")
    }

    fn text_with_hint(&mut self, name: &str, to: bool, hint: &str) -> Result<String, ParseError> {
        let line = self.next_line()?;
        if let Body::Text { name: found, text } = &line.body
            && found == name
            && line.to == to
        {
            if text.is_empty() && name != "with" {
                return Err(ParseError::new(
                    line.number,
                    format!(
                        "text after `{name}|` must not be empty; write the text that the line contains"
                    ),
                ));
            }
            return Ok(text.clone());
        }
        let prefix = if to { "to " } else { "" };
        Err(self.unexpected_with(&line, &format!("`{prefix}{name}|text`"), hint))
    }

    fn read_target(&mut self, to: bool) -> Result<Target, ParseError> {
        let line = self.next_line()?;
        let lower = line.lower();
        if line.to != to {
            return Err(self.unexpected(&line, TARGETS));
        }
        let head = self.target_head(&line, &lower, TARGETS)?;
        self.locate(head, to)
    }

    fn read_scope(&mut self) -> Result<Scope, ParseError> {
        let line = self.next_line()?;
        let lower = line.lower();
        if !line.to && lower == ["all", "lines"] {
            return Ok(Scope::AllLines);
        }
        let wanted = "`all lines`, `lines N..N`, `line` or `block KIND`";
        let head = self.target_head(&line, &lower, wanted)?;
        Ok(Scope::Target(self.locate(head, false)?))
    }

    fn read_place(&mut self, to: bool) -> Result<Place, ParseError> {
        let line = self.next_line()?;
        let lower = line.lower();
        let wanted = "`before TARGET`, `after TARGET`, `before first line` or `after last line`";
        if line.to != to {
            return Err(self.unexpected(&line, wanted));
        }
        match lower.as_slice() {
            ["before", "first", "line"] => Ok(Place::BeforeFirstLine),
            ["after", "last", "line"] => Ok(Place::AfterLastLine),
            [word @ ("before" | "after"), "line", number] if is_number(number) => {
                Err(place_number_error(line.number, word, number, to))
            }
            ["before", rest @ ..] => {
                let head = self.target_head(&line, rest, wanted)?;
                Ok(Place::Before(self.locate(head, to)?))
            }
            ["after", rest @ ..] => {
                let head = self.target_head(&line, rest, wanted)?;
                Ok(Place::After(self.locate(head, to)?))
            }
            _ => Err(self.unexpected(&line, wanted)),
        }
    }

    fn target_head(
        &self,
        line: &Line,
        words: &[&str],
        wanted: &str,
    ) -> Result<TargetHead, ParseError> {
        match words {
            ["lines", range] => lines_head(line.number, range),
            ["line"] => Ok(TargetHead::Line),
            ["line", number] if is_number(number) => Err(ParseError::new(
                line.number,
                format!(
                    "write `lines {number}..{number}`, then `first|TEXT` and `last|TEXT`, \
                     or `line`, then `where|TEXT`"
                ),
            )),
            ["block"] => Err(block_kind_missing(line.number)),
            ["block", word] => block_head(line, word),
            ["block", word, number]
                if is_number(number) && BlockKind::from_keyword(word).is_some() =>
            {
                Err(block_number_error(line, word))
            }
            _ => Err(self.unexpected(line, wanted)),
        }
    }

    fn locate(&mut self, head: TargetHead, to: bool) -> Result<Target, ParseError> {
        Ok(match head {
            TargetHead::Lines(start, end) => Target::Lines {
                start,
                end,
                first: self.text_with_hint("first", to, LINES_HINT)?,
                last: self.text("last", to)?,
            },
            TargetHead::Line => Target::Line {
                where_text: self.text_with_hint("where", to, WHERE_HINT)?,
            },
            TargetHead::Block(kind) => Target::Block {
                kind,
                where_text: self.text_with_hint("where", to, WHERE_HINT)?,
            },
        })
    }
}

fn block_head(line: &Line, word: &str) -> Result<TargetHead, ParseError> {
    if let Some(kind) = BlockKind::from_keyword(word) {
        return Ok(TargetHead::Block(kind));
    }
    if let Some((kind, digits)) = word.split_once(':')
        && BlockKind::from_keyword(kind).is_some()
        && is_number(digits)
    {
        return Err(block_number_error(line, kind));
    }
    Err(ParseError::new(line.number, unknown_kind_message(word)))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit())
}

fn place_number_error(line: usize, word: &str, number: &str, to: bool) -> ParseError {
    let prefix = if to { "to " } else { "" };
    ParseError::new(
        line,
        format!(
            "a place has no line number; write `{prefix}{word} line`, then \
             `{prefix}where|TEXT` on the next line, or `{prefix}{word} lines {number}..{number}`, \
             then `{prefix}first|TEXT` and `{prefix}last|TEXT`"
        ),
    )
}

#[derive(Clone, Copy)]
enum TargetHead {
    Lines(usize, usize),
    Line,
    Block(BlockKind),
}

fn lines_head(number: usize, range: &str) -> Result<TargetHead, ParseError> {
    let Some((first, last)) = range.split_once("..") else {
        return Err(ParseError::new(
            number,
            format!("write `lines A..B` with two numbers; found `lines {range}`"),
        ));
    };
    if first.is_empty() || last.is_empty() {
        return Err(ParseError::new(
            number,
            format!("write `lines A..B` with two numbers; found `lines {range}`"),
        ));
    }
    let start: usize = whole_number(number, first, "the first line number")?;
    let end: usize = whole_number(number, last, "the last line number")?;
    if start > end {
        return Err(ParseError::new(
            number,
            format!("lines {start}..{end}: the first number must not be above the second"),
        ));
    }
    Ok(TargetHead::Lines(start, end))
}

fn header_verb(number: usize, raw: &str) -> Result<&'static str, ParseError> {
    if let Some(error) = top_level(number, raw) {
        return Err(error);
    }
    let text = raw.trim();
    let first = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let Some(word) = text.strip_suffix('{') else {
        if let Some(entry) = verb_entry(&first) {
            let message =
                format!("a statement starts with `{first} {{`, then one field on each line");
            return Err(ParseError::new(number, message).with_help(Help::Form(entry.name)));
        }
        let message = match first.as_str() {
            "}" => "`}` closes no statement; a statement starts with `VERB {`".to_string(),
            "each" => EACH_HINT.to_string(),
            _ => unknown_verb(&first),
        };
        return Err(ParseError::new(number, message));
    };
    let name = word.trim().to_ascii_lowercase();
    if let Some(entry) = verb_entry(&name) {
        return Ok(entry.name);
    }
    if name == "each" {
        return Err(ParseError::new(number, EACH_HINT));
    }
    Err(ParseError::new(number, unknown_verb(&name)))
}

fn unknown_verb(word: &str) -> String {
    format!(
        "unknown verb `{word}`; write {}, then ` {{`",
        verb_list(true)
    )
}

fn whole_number<T: FromStr>(number: usize, text: &str, what: &str) -> Result<T, ParseError> {
    let valid =
        !text.is_empty() && !text.starts_with('0') && text.chars().all(|ch| ch.is_ascii_digit());
    if let (true, Ok(value)) = (valid, text.parse()) {
        return Ok(value);
    }
    Err(ParseError::new(
        number,
        format!("{what} must be a whole number above 0 with no leading zero; found `{text}`"),
    ))
}

fn file_ref(number: usize, word: &str) -> Result<FileRef, ParseError> {
    let mut path = word;
    let mut version = None;
    // Only a trailing `@v` plus digits is a version; any other `@` belongs
    // to the path, as in `packages/@scope/lib/index.ts`.
    if let Some((head, suffix)) = word.rsplit_once('@')
        && let Some(digits) = suffix.strip_prefix(['v', 'V'])
        && !digits.is_empty()
        && digits.chars().all(|ch| ch.is_ascii_digit())
    {
        path = head;
        version = Some(whole_number(number, digits, "the version in @vN")?);
    }
    if path.is_empty() {
        return Err(ParseError::new(number, "a path must not be empty"));
    }
    Ok(FileRef {
        path: path.to_string(),
        version,
    })
}

fn check_version(number: usize, file: &FileRef, needs: bool) -> Result<(), ParseError> {
    match (needs, file.version) {
        (true, None) => Err(missing_version(number, file)),
        (false, Some(_)) => Err(ParseError::new(
            number,
            format!(
                "`@vN` is valid only with `lines N..N`; write `{}` without a version",
                file.path
            ),
        )),
        _ => Ok(()),
    }
}

fn missing_version(number: usize, file: &FileRef) -> ParseError {
    if let Some((head, digits)) = file.path.rsplit_once('@')
        && !head.is_empty()
        && is_number(digits)
    {
        return ParseError::new(
            number,
            format!("a version is `@v` and a number; write `{head}@v{digits}`"),
        );
    }
    ParseError::new(
        number,
        format!(
            "`lines N..N` needs a version; write `{}@vN` with the version from your read",
            file.path
        ),
    )
}

fn is_lines(target: &Target) -> bool {
    matches!(target, Target::Lines { .. })
}

fn place_is_lines(place: &Place) -> bool {
    match place {
        Place::Before(target) | Place::After(target) => is_lines(target),
        Place::BeforeFirstLine | Place::AfterLastLine => false,
    }
}
