use crate::ast::{Help, ParseFailure, Program, Statement};
use crate::diagnose::{
    after_end_error, blank_error, brace_statement, end_needs_line_end, no_end_error,
    no_field_error, no_text_error, outside_error,
};
use crate::diagnostic::Diagnostic;
use crate::lines::{Field, Kind, classify};
use crate::statement::Reader;

/// Read a program in the pipe notation. The input is not repaired: a
/// program in a wrong form is an error. Layout carries no meaning, so
/// the indent of a line and the blank lines between fields and statements
/// do not count. The parser reports one error for each bad statement.
/// One leading byte order mark is dropped, because editors add it.
pub fn parse(source: &str) -> Result<Program, ParseFailure> {
    parse_mapped(source).map(|parsed| parsed.program)
}

/// A program, and the notes of its repairs. The parser does not repair, so
/// the notes are always empty and a line of the tree is a line of the input.
pub struct Parsed {
    pub program: Program,
    pub notes: Vec<String>,
}

impl Parsed {
    /// The line of the sent text for a line of the tree: the same line.
    #[must_use]
    pub fn sent_line(&self, line: usize) -> usize {
        line
    }
}

/// `parse`, with the notes of its repairs (always empty).
pub fn parse_noted(source: &str) -> Result<(Program, Vec<String>), ParseFailure> {
    parse_mapped(source).map(|parsed| (parsed.program, parsed.notes))
}

pub fn parse_mapped(source: &str) -> Result<Parsed, ParseFailure> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if let Err(error) = check_line_ends(source) {
        return Err(failure(source, vec![error]));
    }
    let mut lines: Vec<&str> = source.split('\n').collect();
    let complete = lines.last() == Some(&"");
    if complete {
        lines.pop();
    }
    let mut run = Run {
        lines: &lines,
        complete,
        statements: Vec::new(),
        errors: Vec::new(),
        open: None,
        skipping: false,
        blank: None,
        ended: false,
    };
    run.read();
    run.finish(source)
}

fn failure(source: &str, errors: Vec<Diagnostic>) -> ParseFailure {
    let mut shown = Vec::new();
    for error in errors {
        shown.push(error.with_source(source));
    }
    ParseFailure { errors: shown }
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

/// A statement that has its verb line and some fields so far.
struct Open {
    verb: &'static str,
    line: usize,
    fields: Vec<Field>,
}

struct Run<'text> {
    lines: &'text [&'text str],
    /// True when the input ends with a line end.
    complete: bool,
    statements: Vec<Statement>,
    errors: Vec<Diagnostic>,
    open: Option<Open>,
    /// True after an error in a statement: lines are skipped down to the
    /// next verb line or `end`.
    skipping: bool,
    /// The first blank line after the last line that is not blank.
    blank: Option<usize>,
    ended: bool,
}

impl Run<'_> {
    fn read(&mut self) {
        let mut index = 0;
        while index < self.lines.len() && !self.ended {
            if let Some((error, next)) = brace_statement(self.lines, index) {
                self.fail(error);
                self.blank = None;
                index = next;
                continue;
            }
            self.line(index);
            index += 1;
        }
        if self.ended {
            for (offset, raw) in self.lines[index..].iter().enumerate() {
                if !raw.trim_matches([' ', '\t']).is_empty() {
                    self.errors.push(after_end_error(index + offset + 1));
                    break;
                }
            }
        }
    }

    /// An error inside a statement: drop the statement and skip its lines.
    fn fail(&mut self, error: Diagnostic) {
        self.errors.push(error);
        self.open = None;
        self.skipping = true;
    }

    fn line(&mut self, index: usize) {
        let number = index + 1;
        let kind = match classify(number, self.lines[index]) {
            Ok(kind) => kind,
            Err(error) => {
                if !self.skipping {
                    self.fail(error);
                }
                return;
            }
        };
        match kind {
            Kind::Blank => {
                self.blank.get_or_insert(number);
                return;
            }
            Kind::Verb(verb) => {
                self.close(number);
                self.skipping = false;
                self.open = Some(Open {
                    verb,
                    line: number,
                    fields: Vec::new(),
                });
            }
            Kind::End => {
                self.close(number);
                self.ended = true;
                if !self.complete && number == self.lines.len() {
                    self.errors.push(end_needs_line_end(number));
                }
            }
            Kind::Field(name) if !self.skipping => self.field(name, number),
            Kind::Text(text) if !self.skipping => self.text(text, number),
            Kind::Field(_) | Kind::Text(_) => {}
        }
        self.blank = None;
    }

    fn field(&mut self, name: &'static str, number: usize) {
        let Some(open) = self.open.as_mut() else {
            self.fail(outside_error(number, "a field name"));
            return;
        };
        if let Some(last) = open.fields.last()
            && last.values.is_empty()
        {
            let error = no_text_error(last.line, last.name);
            self.fail(error);
            return;
        }
        open.fields.push(Field {
            name,
            line: number,
            values: Vec::new(),
        });
    }

    fn text(&mut self, text: String, number: usize) {
        let Some(open) = self.open.as_mut() else {
            self.fail(outside_error(number, "a '|' line"));
            return;
        };
        let Some(field) = open.fields.last_mut() else {
            self.fail(no_field_error(number));
            return;
        };
        if let Some(blank) = self.blank {
            let error = blank_error(blank, field.name);
            self.fail(error);
            return;
        }
        field.values.push(text);
    }

    /// End the open statement at line `number`: the next verb line or the
    /// `end` line.
    fn close(&mut self, number: usize) {
        let Some(open) = self.open.take() else {
            return;
        };
        if let Some(last) = open.fields.last()
            && last.values.is_empty()
        {
            self.errors.push(no_text_error(last.line, last.name));
            return;
        }
        let verb = open.verb;
        match statement(open, number) {
            Ok(statement) => self.statements.push(statement),
            Err(error) => self.errors.push(error.with_form(Help::Form(verb))),
        }
    }

    fn finish(mut self, source: &str) -> Result<Parsed, ParseFailure> {
        if !self.ended && self.errors.is_empty() {
            // A statement still open is cut off: report the missing end only.
            let mut last = None;
            for (index, raw) in self.lines.iter().enumerate() {
                if !raw.trim_matches([' ', '\t']).is_empty() {
                    last = Some(index + 1);
                }
            }
            if let Some(number) = last {
                self.errors.push(no_end_error(number));
            }
        }
        if self.errors.is_empty() && self.statements.is_empty() {
            self.errors.push(
                Diagnostic::new(1, "the program is empty")
                    .help("write one or more statements, then the 'end' line")
                    .with_form(Help::Verbs),
            );
        }
        if !self.errors.is_empty() {
            return Err(failure(source, self.errors));
        }
        Ok(Parsed {
            program: Program {
                statements: self.statements,
            },
            notes: Vec::new(),
        })
    }
}

fn statement(open: Open, close: usize) -> Result<Statement, Diagnostic> {
    let mut reader = Reader::new(open.fields, open.verb, close);
    let verb = match open.verb {
        "replace" => reader.replace()?,
        "delete" => reader.delete()?,
        "insert" => reader.insert()?,
        "move" => reader.move_verb()?,
        "create" => reader.create()?,
        _ => reader.sub()?,
    };
    reader.finish()?;
    Ok(Statement {
        line: open.line,
        verb,
    })
}
