use std::str::FromStr;

use crate::ast::{
    BlockKind, FileRef, Help, ParseFailure, Place, Program, Scope, Statement, Target, Verb,
};
use crate::diagnose::{
    block_kind_missing, block_number_error, check_path_words, each_error, has_bad_field_indent,
    second_file_error, top_level, unknown_kind_error,
};
use crate::diagnostic::Diagnostic;
use crate::lines::{Body, Line, classify};
use crate::reference::verb_entry;

const LINES_HINT: &str = "write `first|TEXT` and `last|TEXT` with text from the first and the \
                          last line of the span";
const WHERE_HINT: &str = "write `where|TEXT` with the text that the line contains";
const REGION_HINT: &str = "write `from|TEXT`, then `until|TEXT`, below `region`";
const TARGETS: &str = "`lines N..N`, `line`, `block KIND` or `region`";

/// Read a program. The text must equal the canonical print of the result.
/// The parser reports one error for each bad statement.
/// One leading byte order mark is dropped, because editors add it and
/// `trim` keeps it. The canonical print never has one, so a program
/// that starts with it still round-trips.
pub fn parse(source: &str) -> Result<Program, ParseFailure> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if let Err(error) = check_line_ends(source) {
        return Err(failure(source, vec![error], false));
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
        errors.push(
            Diagnostic::new(1, "the program is empty")
                .help("write one or more statements")
                .with_form(Help::Verbs),
        );
    }
    if !errors.is_empty() {
        let layout_note = has_bad_field_indent(source, &errors);
        return Err(failure(source, errors, layout_note));
    }
    let program = Program { statements };
    if let Err(error) = check_canonical(source, &program) {
        return Err(failure(source, vec![error], false));
    }
    Ok(program)
}

fn failure(source: &str, errors: Vec<Diagnostic>, layout_note: bool) -> ParseFailure {
    let mut shown = Vec::new();
    for error in errors {
        shown.push(error.with_source(source));
    }
    ParseFailure {
        errors: shown,
        layout_note,
    }
}

fn check_line_ends(source: &str) -> Result<(), Diagnostic> {
    for (index, line) in source.split('\n').enumerate() {
        if line.contains('\r') {
            return Err(Diagnostic::new(index + 1, "carriage return found")
                .at("\r")
                .help("end each line with LF, not CRLF"));
        }
    }
    Ok(())
}

/// The error carries the canonical print, so the agent can send it back.
fn check_canonical(source: &str, program: &Program) -> Result<(), Diagnostic> {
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
        let mut error = Diagnostic::new(number, "the layout is not canonical")
            .label(layout_label(want, found))
            .help("tx read your program as the program below; send it")
            .help_lines(corrected.split('\n'))
            .with_form(Help::None);
        if let Some(text) = number.checked_sub(1).and_then(|at| actual.get(at)) {
            error = error.span(0, text.chars().count());
        }
        return Err(error);
    }
    Ok(())
}

/// The short fix for the first line where the source differs from the print.
fn layout_label(want: Option<&str>, found: Option<&str>) -> String {
    match (want, found) {
        (Some(""), None) => "end the program with a line end".to_string(),
        (None, _) => "remove this empty line".to_string(),
        (Some(want), Some(found)) if found.trim().is_empty() && want.is_empty() => {
            "remove the spaces from this empty line".to_string()
        }
        (Some(want), Some(found)) if found.trim().is_empty() => {
            let _ = want;
            "remove this empty line".to_string()
        }
        (Some(want), Some(found)) if found.trim_end() == want => {
            "remove the spaces at the end of this line".to_string()
        }
        (Some(""), Some(_)) => "write an empty line between statements".to_string(),
        (Some(want), _) => format!("write `{want}`"),
    }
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

    fn next_line(&mut self) -> Result<Line, Diagnostic> {
        let Some(raw) = self.lines.get(self.index) else {
            return Err(Diagnostic::new(
                self.open_line,
                format!("{} statement has no closing `}}`", self.verb),
            )
            .label("this statement never closes")
            .help("write `}` on its own line after the last field"));
        };
        self.index += 1;
        classify(self.index, raw)
    }

    /// An error for a line that is in the wrong place, or `None` when the
    /// line is only not what the field wants.
    fn misplaced(&self, line: &Line) -> Option<Diagnostic> {
        let first = line.lower().first().copied().unwrap_or("");
        let number = line.number;
        if line.to && self.verb != "move" {
            return Some(
                Diagnostic::new(number, "a `to` line outside a move statement")
                    .help("remove this line"),
            );
        }
        if first == "file" {
            return Some(second_file_error(line, self.verb));
        }
        if first == "each" {
            return Some(each_error(number));
        }
        if first == "expect" && self.verb != "sub" {
            return Some(
                Diagnostic::new(number, "`expect` outside a sub statement")
                    .help("remove this line"),
            );
        }
        if matches!(line.body, Body::Words { .. }) && line.shown.ends_with('{') {
            return Some(
                Diagnostic::new(
                    number,
                    format!("a statement starts inside a {} statement", self.verb),
                )
                .help(format!(
                    "write `}}` on its own line before this line, to close the {} statement",
                    self.verb
                )),
            );
        }
        if let Body::Text { name, .. } = &line.body
            && name == "with"
            && !matches!(self.verb, "replace" | "insert" | "sub")
        {
            return Some(
                Diagnostic::new(number, format!("{} takes no `with|` line", self.verb))
                    .help("remove this line"),
            );
        }
        None
    }

    fn blank_line(&self, line: &Line, wanted: &str) -> Diagnostic {
        let number = line.number;
        if wanted == "`}`" {
            return Diagnostic::new(
                number,
                format!("{} statement has no closing `}}`", self.verb),
            )
            .label("the statement ends before this empty line")
            .help("write `}` on its own line before this empty line");
        }
        if wanted.ends_with("`}`") {
            return Diagnostic::new(
                number,
                format!("empty line inside a {} statement", self.verb),
            )
            .help("write `}` to close the statement, or `with|` for an empty text line");
        }
        Diagnostic::new(number, "empty line inside a statement").help("remove this empty line")
    }

    fn unexpected(&self, line: &Line, wanted: &str) -> Diagnostic {
        self.unexpected_with(line, wanted, "")
    }

    /// `hint` is the help of an `expected` error. Other errors say more.
    fn unexpected_with(&self, line: &Line, wanted: &str, hint: &str) -> Diagnostic {
        if matches!(line.body, Body::Blank) {
            return self.blank_line(line, wanted);
        }
        if let Some(error) = self.misplaced(line) {
            return error;
        }
        let error =
            Diagnostic::new(line.number, format!("expected {wanted}")).label("found this line");
        if hint.is_empty() {
            return error;
        }
        error.help(hint)
    }

    fn statement(&mut self) -> Result<Statement, Diagnostic> {
        let number = self.index + 1;
        let raw = self.lines[self.index];
        self.index += 1;
        self.verb = header_verb(number, raw)?;
        self.open_line = number;
        match self.body(number) {
            Ok(statement) => Ok(statement),
            Err(error) => Err(error.with_form(Help::Form(self.verb))),
        }
    }

    fn body(&mut self, number: usize) -> Result<Statement, Diagnostic> {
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

    fn files(&self, line: &Line) -> Result<Vec<FileRef>, Diagnostic> {
        if line.to || line.lower().first() != Some(&"file") {
            return Err(self.unexpected(line, "`file PATH`"));
        }
        check_path_words(line, self.verb)?;
        let mut files: Vec<FileRef> = Vec::new();
        for (index, word) in line.words()[1..].iter().enumerate() {
            let file = file_ref(line.number, word)?;
            if files.iter().any(|seen| seen.path == file.path) {
                let mut error =
                    Diagnostic::new(line.number, "path named twice").help("write each path once");
                if let Some((start, _)) = line.words_span(index + 1) {
                    error = error.span(start, word.chars().count());
                }
                return Err(error);
            }
            files.push(file);
        }
        if files.is_empty() {
            return Err(Diagnostic::new(line.number, "a file line has no path")
                .help("write")
                .help_lines(["  file PATH"]));
        }
        Ok(files)
    }

    fn replace(&mut self, mut files: Vec<FileRef>) -> Result<Verb, Diagnostic> {
        let file_line = self.index;
        let file = files.remove(0);
        let target = self.read_target(false)?;
        check_version(file_line, &file, is_lines(&target), "", true)?;
        let with = self.with_lines()?;
        Ok(Verb::Replace { file, target, with })
    }

    fn delete(&mut self, mut files: Vec<FileRef>) -> Result<Verb, Diagnostic> {
        let file_line = self.index;
        let file = files.remove(0);
        let target = self.read_target(false)?;
        check_version(file_line, &file, is_lines(&target), "", true)?;
        self.close()?;
        Ok(Verb::Delete { file, target })
    }

    fn insert(&mut self, mut files: Vec<FileRef>) -> Result<Verb, Diagnostic> {
        let file_line = self.index;
        let file = files.remove(0);
        let place = self.read_place(false)?;
        check_version(file_line, &file, place_is_lines(&place), "", true)?;
        let with = self.with_lines()?;
        Ok(Verb::Insert { file, place, with })
    }

    fn move_verb(&mut self, mut files: Vec<FileRef>) -> Result<Verb, Diagnostic> {
        let file_line = self.index;
        let file = files.remove(0);
        let target = self.read_target(false)?;
        check_version(file_line, &file, is_lines(&target), "", true)?;
        let line = self.next_line()?;
        if line.to && line.lower().first() == Some(&"file") {
            check_path_words(&line, self.verb)?;
            if line.words().len() < 2 {
                return Err(Diagnostic::new(line.number, "a file line has no path")
                    .help("write")
                    .help_lines(["  to file PATH"]));
            }
        }
        let (true, Some(&"file"), [_, path]) = (line.to, line.lower().first(), line.words()) else {
            return Err(self.unexpected(&line, "`to file PATH`"));
        };
        let to_file = file_ref(line.number, path)?;
        let to_place = self.read_place(true)?;
        check_version(
            line.number,
            &to_file,
            place_is_lines(&to_place),
            "to ",
            true,
        )?;
        self.close()?;
        Ok(Verb::Move {
            file,
            target,
            to_file,
            to_place,
        })
    }

    fn sub(&mut self, files: Vec<FileRef>) -> Result<Verb, Diagnostic> {
        let file_line = self.index;
        let scope = self.read_scope()?;
        let needs_version = matches!(&scope, Scope::Target(target) if is_lines(target));
        if matches!(scope, Scope::Target(_)) && files.len() > 1 {
            return Err(
                Diagnostic::new(file_line, "a sub with a target has several paths")
                    .help("write one path, or write `all lines` as the scope"),
            );
        }
        let lone = files.len() == 1;
        for file in &files {
            check_version(file_line, file, needs_version, "", lone)?;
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

    fn sub_with(&mut self) -> Result<String, Diagnostic> {
        let line = self.next_line()?;
        match line.body {
            Body::Text { ref name, ref text } if name == "with" && !line.to => Ok(text.clone()),
            _ => Err(self.unexpected(&line, "`with|text`")),
        }
    }

    fn expect_line(&mut self) -> Result<usize, Diagnostic> {
        let line = self.next_line()?;
        let number = line.number;
        match (&line.body, line.lower().as_slice()) {
            (Body::Close, _) => Err(Diagnostic::new(number, "sub has no `expect` line")
                .label("the statement ends here")
                .help("write the exact number of substitutions before the `}`")
                .help_lines(["  expect N"])),
            (Body::Text { name, .. }, _) if name == "with" => {
                Err(Diagnostic::new(number, "sub has a second `with|` line")
                    .note("sub takes exactly one `with|` line")
                    .help("remove this line"))
            }
            (Body::Words { .. }, ["expect", "any"]) if !line.to => {
                Err(Diagnostic::new(number, "`expect any` is not in v0")
                    .at("any")
                    .help("write the exact number of substitutions")
                    .help_lines(["  expect N"]))
            }
            (Body::Words { .. }, ["expect", count]) if !line.to => {
                whole_number(number, count, "the number after `expect`", count)
            }
            _ => Err(self.unexpected(&line, "`expect N`")),
        }
    }

    fn close(&mut self) -> Result<(), Diagnostic> {
        let line = self.next_line()?;
        if matches!(line.body, Body::Close) {
            return Ok(());
        }
        Err(self.unexpected(&line, "`}`"))
    }

    fn with_lines(&mut self) -> Result<Vec<String>, Diagnostic> {
        let mut texts = Vec::new();
        loop {
            let line = self.next_line()?;
            match &line.body {
                Body::Text { name, text } if name == "with" && !line.to => texts.push(text.clone()),
                Body::Close if texts.is_empty() => {
                    return Err(Diagnostic::new(
                        line.number,
                        format!("{} has no `with|` line", self.verb),
                    )
                    .label("the statement ends here")
                    .help("write one or more `with|` lines before the `}`")
                    .help_lines(["  with|TEXT"]));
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
    fn text(&mut self, name: &str, to: bool) -> Result<String, Diagnostic> {
        self.text_with_hint(name, to, "")
    }

    fn text_with_hint(&mut self, name: &str, to: bool, hint: &str) -> Result<String, Diagnostic> {
        let line = self.next_line()?;
        if let Body::Text { name: found, text } = &line.body
            && found == name
            && line.to == to
        {
            if text.is_empty() && name != "with" {
                return Err(
                    Diagnostic::new(line.number, format!("text after `{name}|` is empty"))
                        .at(format!("{name}|"))
                        .help(format!(
                            "write the text that the line contains after `{name}|`"
                        )),
                );
            }
            return Ok(text.clone());
        }
        let prefix = if to { "to " } else { "" };
        Err(self.unexpected_with(&line, &format!("`{prefix}{name}|text`"), hint))
    }

    fn read_target(&mut self, to: bool) -> Result<Target, Diagnostic> {
        let line = self.next_line()?;
        let lower = line.lower();
        if line.to != to {
            return Err(self.unexpected(&line, TARGETS));
        }
        let head = self.target_head(&line, &lower, TARGETS)?;
        self.locate(head, to)
    }

    fn read_scope(&mut self) -> Result<Scope, Diagnostic> {
        let line = self.next_line()?;
        let lower = line.lower();
        if !line.to && lower == ["all", "lines"] {
            return Ok(Scope::AllLines);
        }
        let wanted = "`all lines`, `lines N..N`, `line`, `block KIND` or `region`";
        let head = self.target_head(&line, &lower, wanted)?;
        Ok(Scope::Target(self.locate(head, false)?))
    }

    fn read_place(&mut self, to: bool) -> Result<Place, Diagnostic> {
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
    ) -> Result<TargetHead, Diagnostic> {
        match words {
            ["lines", range] => lines_head(line.number, range),
            ["line"] => Ok(TargetHead::Line),
            ["region"] => Ok(TargetHead::Region),
            ["line", number] if is_number(number) => Err(line_number_error(line, number)),
            ["block"] => Err(block_kind_missing(line.number)),
            ["block", word] => block_head(line, word),
            ["block", word, number]
                if is_number(number) && BlockKind::from_keyword(word).is_some() =>
            {
                Err(block_number_error(line, word, number))
            }
            _ => Err(self.unexpected(line, wanted)),
        }
    }

    fn locate(&mut self, head: TargetHead, to: bool) -> Result<Target, Diagnostic> {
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
            TargetHead::Region => Target::Region {
                from: self.text_with_hint("from", to, REGION_HINT)?,
                until: self.text("until", to)?,
            },
        })
    }
}

fn block_head(line: &Line, word: &str) -> Result<TargetHead, Diagnostic> {
    if let Some(kind) = BlockKind::from_keyword(word) {
        return Ok(TargetHead::Block(kind));
    }
    if let Some((kind, digits)) = word.split_once(':')
        && BlockKind::from_keyword(kind).is_some()
        && is_number(digits)
    {
        return Err(block_number_error(line, kind, &format!(":{digits}")));
    }
    Err(unknown_kind_error(line.number, word))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit())
}

/// The lines that name a span from a read, with a number as the span.
fn span_lines(prefix: &str, place: &str, number: &str) -> Vec<String> {
    vec![
        format!("  {prefix}{place}lines {number}..{number}"),
        format!("  {prefix}first|TEXT"),
        format!("  {prefix}last|TEXT"),
    ]
}

fn place_number_error(line: usize, word: &str, number: &str, to: bool) -> Diagnostic {
    let prefix = if to { "to " } else { "" };
    Diagnostic::new(line, "a place has no line number")
        .at(number)
        .note("to name a span from a read, write this instead")
        .note_lines(span_lines(prefix, &format!("{word} "), number))
        .help("write")
        .help_lines([
            format!("  {prefix}{word} line"),
            format!("  {prefix}where|TEXT"),
        ])
}

fn line_number_error(line: &Line, number: &str) -> Diagnostic {
    let prefix = if line.to { "to " } else { "" };
    Diagnostic::new(line.number, "`line` takes no number")
        .at(number)
        .note("to name a span from a read, write this instead")
        .note_lines(span_lines(prefix, "", number))
        .help("write")
        .help_lines([format!("  {prefix}line"), format!("  {prefix}where|TEXT")])
}

#[derive(Clone, Copy)]
enum TargetHead {
    Lines(usize, usize),
    Line,
    Block(BlockKind),
    Region,
}

fn lines_head(number: usize, range: &str) -> Result<TargetHead, Diagnostic> {
    let Some((first, last)) = range.split_once("..") else {
        return Err(span_error(number, range));
    };
    if first.is_empty() || last.is_empty() {
        return Err(span_error(number, range));
    }
    let start: usize = whole_number(number, first, "the first line number", first)?;
    let end: usize = whole_number(number, last, "the last line number", last)?;
    if start > end {
        return Err(
            Diagnostic::new(number, "the first line number is above the second")
                .at(range)
                .label(format!("{start} is above {end}"))
                .help(format!(
                    "write the lower number first, as `lines {end}..{start}`"
                )),
        );
    }
    Ok(TargetHead::Lines(start, end))
}

fn span_error(number: usize, range: &str) -> Diagnostic {
    let suggestion = if is_number(range) {
        format!("{range}..{range}")
    } else {
        "N..N".to_string()
    };
    Diagnostic::new(
        number,
        format!("`lines {range}` is not a span of two numbers"),
    )
    .at(range)
    .label("expected `N..N`")
    .help(format!("write `lines {suggestion}`"))
}

fn header_verb(number: usize, raw: &str) -> Result<&'static str, Diagnostic> {
    if let Some(error) = top_level(number, raw) {
        return Err(error);
    }
    let text = raw.trim();
    let shown = text.split_whitespace().next().unwrap_or("");
    let first = shown.to_ascii_lowercase();
    let Some(word) = text.strip_suffix('{') else {
        return Err(headerless(number, &first, shown));
    };
    let name = word.trim().to_ascii_lowercase();
    if let Some(entry) = verb_entry(&name) {
        return Ok(entry.name);
    }
    if name == "each" {
        return Err(each_error(number));
    }
    Err(unknown_verb(number, &name, word.trim()))
}

/// A header line without a `{` at its end.
fn headerless(number: usize, first: &str, shown: &str) -> Diagnostic {
    if let Some(entry) = verb_entry(first) {
        return Diagnostic::new(number, "a statement header has no `{`")
            .help(format!("write `{first} {{`, then one field on each line"))
            .with_form(Help::Form(entry.name));
    }
    match first {
        "}" => Diagnostic::new(number, "`}` closes no statement")
            .note("a statement starts with `VERB {`")
            .help("remove this line"),
        "each" => each_error(number),
        _ => unknown_verb(number, first, shown),
    }
}

fn unknown_verb(number: usize, word: &str, shown: &str) -> Diagnostic {
    Diagnostic::new(number, format!("unknown verb `{word}`"))
        .at(shown)
        .label("not a verb")
        .help("write one verb of the notation, then ` {`")
        .with_form(Help::Verbs)
}

fn whole_number<T: FromStr>(
    number: usize,
    text: &str,
    what: &str,
    mark: &str,
) -> Result<T, Diagnostic> {
    let valid =
        !text.is_empty() && !text.starts_with('0') && text.chars().all(|ch| ch.is_ascii_digit());
    if let (true, Ok(value)) = (valid, text.parse()) {
        return Ok(value);
    }
    Err(
        Diagnostic::new(number, format!("{what} must be a whole number above 0"))
            .at(mark)
            .label(format!("found `{text}`"))
            .help("write a whole number above 0 with no leading zero"),
    )
}

fn file_ref(number: usize, word: &str) -> Result<FileRef, Diagnostic> {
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
        version = Some(whole_number(
            number,
            digits,
            "the version in @vN",
            &word[head.len()..],
        )?);
    }
    if path.is_empty() {
        return Err(Diagnostic::new(number, "a path is empty")
            .at(word)
            .help(format!("write a path before `{word}`")));
    }
    Ok(FileRef {
        path: path.to_string(),
        version,
    })
}

/// `prefix` is `to ` for the destination of a move. `lone` is false for a
/// `file` line of a sub with several paths, where one line cannot name the fix.
fn check_version(
    number: usize,
    file: &FileRef,
    needs: bool,
    prefix: &str,
    lone: bool,
) -> Result<(), Diagnostic> {
    match (needs, file.version) {
        (true, None) => Err(missing_version(number, file, prefix, lone)),
        (false, Some(version)) => {
            let error = Diagnostic::new(number, "a version is valid only with `lines N..N`")
                .at(format!("@v{version}"));
            Err(if lone {
                error
                    .help("write")
                    .help_lines([format!("  {prefix}file {}", file.path)])
            } else {
                error.help(format!("write `{}` without a version", file.path))
            })
        }
        _ => Ok(()),
    }
}

fn missing_version(number: usize, file: &FileRef, prefix: &str, lone: bool) -> Diagnostic {
    if let Some((head, digits)) = file.path.rsplit_once('@')
        && !head.is_empty()
        && is_number(digits)
    {
        let error =
            Diagnostic::new(number, "a version is `@v` and a number").at(format!("@{digits}"));
        return if lone {
            error
                .help("write")
                .help_lines([format!("  {prefix}file {head}@v{digits}")])
        } else {
            error.help(format!("write `{head}@v{digits}`"))
        };
    }
    let error = Diagnostic::new(number, "`lines N..N` needs a version")
        .at(file.path.as_str())
        .label("no version");
    if lone {
        return error
            .note("write the version from your read of the file in place of N")
            .help("write")
            .help_lines([format!("  {prefix}file {}@vN", file.path)]);
    }
    error.help(format!(
        "write `{}@vN` with the version from your read",
        file.path
    ))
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
