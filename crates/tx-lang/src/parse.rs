use std::borrow::Cow;

use crate::ast::{Help, ParseFailure, Program, Statement, Verb};
use crate::diagnose::{each_error, top_level};
use crate::diagnostic::Diagnostic;
use crate::lines::{
    FIELD_NAMES, Field, Head, Repair, check_form, read_head, repair_head, to_error,
};
use crate::reference::verb_entry;
use crate::refield::refield;
use crate::statement::Reader;

/// Read a program. The text must equal the canonical print of the result,
/// except in five forms that ADR-0011 allows: the `with` of replace, insert
/// and create may hold one line in a block, a block line of no more
/// spaces than the block indent reads as an empty line, a program
/// whose every line has the same extra indent reads as one without it,
/// a statement whose lines after the header share an extra indent
/// does too (`reindent`), and a field on one line may have any indent.
/// The parser reports one error for each bad statement.
/// One leading byte order mark is dropped, because editors add it and
/// `trim` keeps it. The canonical print never has one, so a program
/// that starts with it still round-trips.
pub fn parse(source: &str) -> Result<Program, ParseFailure> {
    parse_noted(source).map(|(program, _)| program)
}

/// A program, the notes of its repairs, and where its lines came from.
pub struct Parsed {
    pub program: Program,
    pub notes: Vec<String>,
    /// For each line of the text that the tree describes, the line of the
    /// text that was sent. A repair can add or drop lines, so the two differ.
    lines: Vec<usize>,
}

impl Parsed {
    /// The line of the sent text for a line of the tree. A line that the
    /// map does not hold is its own line.
    #[must_use]
    pub fn sent_line(&self, line: usize) -> usize {
        let found = line.checked_sub(1).and_then(|index| self.lines.get(index));
        found.copied().unwrap_or(line)
    }
}

/// `parse`, and a note for each block whose lines tx read as written
/// because they lack the margin (see `block_values`).
pub fn parse_noted(source: &str) -> Result<(Program, Vec<String>), ParseFailure> {
    parse_mapped(source).map(|parsed| (parsed.program, parsed.notes))
}

/// `parse_noted`, and the map from the lines of the tree to the lines of
/// `source`.
pub fn parse_mapped(source: &str) -> Result<Parsed, ParseFailure> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if let Err(error) = check_line_ends(source) {
        return Err(failure(source, vec![error], false));
    }
    let dedented = dedent(source);
    let source = dedented.as_deref().unwrap_or(source);
    let mut lines: Vec<&str> = source.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut parser = Parser {
        lines,
        index: 0,
        verb: "",
        open_line: 1,
        closed: false,
        bad_indent: false,
        repaired: Vec::new(),
        as_written: false,
        fixes: Vec::new(),
        notes: Vec::new(),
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
        // Fields of the wrong shape that have one reading: read the
        // rewritten text, and keep the first error when it fails.
        if let Some(parsed) = read_refielded(source) {
            return Ok(parsed);
        }
        return Err(failure(source, errors, parser.bad_indent));
    }
    let program = Program { statements };
    let margins = parser.restore_margins(source);
    let actual = apply_fixes(&margins, &parser.fixes);
    if let Err(error) = check_canonical(&actual, &program) {
        let fixed = reindent(source).and_then(|text| parse_mapped(&text).ok());
        // The same program, so the indent was only layout.
        if let Some(fixed) = fixed.filter(|fixed| fixed.program == program) {
            return Ok(Parsed {
                program: fixed.program,
                notes: parser.notes,
                lines: fixed.lines,
            });
        }
        return Err(failure(source, vec![error], false));
    }
    let lines = dropped_lines(&program, &parser.fixes);
    Ok(Parsed {
        program,
        notes: parser.notes,
        lines,
    })
}

/// The text with each repaired line in its canonical spelling. A fix with
/// no line drops the line.
fn apply_fixes<'text>(text: &'text str, fixes: &[(usize, Option<String>)]) -> Cow<'text, str> {
    if fixes.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut lines: Vec<Option<&str>> = text.split('\n').map(Some).collect();
    for (number, line) in fixes {
        lines[number - 1] = line.as_deref();
    }
    let kept: Vec<&str> = lines.into_iter().flatten().collect();
    Cow::Owned(kept.join("\n"))
}

/// Read the text that `refield` rewrites, with the lines of the tree
/// mapped to the lines of `source`.
fn read_refielded(source: &str) -> Option<Parsed> {
    let (text, mut notes, origin) = refield(source)?;
    let inner = parse_mapped(&text).ok()?;
    let mut lines = Vec::new();
    for number in 1..=origin.len() {
        let rewritten = inner.sent_line(number);
        lines.push(origin.get(rewritten - 1).copied().unwrap_or(rewritten));
    }
    notes.extend(inner.notes);
    Some(Parsed {
        program: inner.program,
        notes,
        lines,
    })
}

/// For each printed line of each statement, the line of the text. A fix
/// that drops a line makes the printed form shorter than the text, and the
/// diagnostics count the printed lines. Empty when no fix drops a line.
fn dropped_lines(program: &Program, fixes: &[(usize, Option<String>)]) -> Vec<usize> {
    let mut dropped: Vec<usize> = Vec::new();
    for (number, line) in fixes {
        if line.is_none() {
            dropped.push(*number);
        }
    }
    dropped.sort_unstable();
    let mut lines: Vec<usize> = Vec::new();
    if dropped.is_empty() {
        return lines;
    }
    for statement in &program.statements {
        let printed = Program {
            statements: vec![statement.clone()],
        };
        for row in 0..printed.to_string().lines().count() {
            let mut number = statement.line + row;
            for number_dropped in &dropped {
                if *number_dropped >= statement.line && *number_dropped <= number {
                    number += 1;
                }
            }
            for filler in lines.len()..statement.line - 1 {
                lines.push(filler + 1);
            }
            lines.resize(lines.len().max(statement.line + row), 0);
            lines[statement.line + row - 1] = number;
        }
    }
    lines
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

/// True for an empty line and for a line of spaces. An agent often gives a
/// blank line of a block the indent of the lines around it. Those spaces
/// hold no text, so tx reads the line as an empty line.
fn only_spaces(line: &str) -> bool {
    line.bytes().all(|byte| byte == b' ')
}

/// An agent that indents its heredoc gives every line the same extra
/// indent. The program means the same without it, so tx drops it.
fn dedent(source: &str) -> Option<String> {
    let lead = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let first = source.split('\n').find(|line| !only_spaces(line))?;
    let indent = lead(first);
    let shallower = |line: &&str| !only_spaces(line) && lead(line) < indent;
    if indent == 0 || source.split('\n').any(|line| shallower(&line)) {
        return None;
    }
    let mut lines = Vec::new();
    for line in source.split('\n') {
        // A line of spaces keeps those past the indent: they can be a value.
        lines.push(&line[indent.min(line.len())..]);
    }
    Some(lines.join("\n"))
}

/// An agent often writes every line of a statement after the header one
/// level too deep: fields on four spaces, and the closer on none or two.
/// With the same extra indent on each of those lines, the program means
/// the same without it, so tx drops it. A block value that would start
/// past the indent of its field keeps the error: the spaces may be text.
fn reindent(source: &str) -> Option<String> {
    let lead = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let lines: Vec<&str> = source.split('\n').collect();
    let (mut out, mut at, mut changed) = (Vec::new(), 0, false);
    while at < lines.len() {
        let header = lines[at];
        at += 1;
        out.push(header.to_string());
        if only_spaces(header) {
            continue;
        }
        if !is_header(header) {
            return None;
        }
        let extra = lines.get(at).map_or(0, |line| lead(line)).saturating_sub(2);
        let close = lines[at..]
            .iter()
            .position(|line| line.trim() == "}" && [0, extra].contains(&lead(line)))?;
        let mut body = Vec::new();
        for line in &lines[at..at + close] {
            if !only_spaces(line) && lead(line) < extra {
                return None;
            }
            body.push(line[extra.min(line.len())..].to_string());
        }
        if extra > 0 && !values_keep_their_indent(&body, header.starts_with("replace ")) {
            return None;
        }
        changed |= extra > 0;
        out.extend(body);
        out.push("}".to_string());
        at += close + 1;
    }
    changed.then(|| out.join("\n"))
}

/// True when each block value of the statement body starts two spaces past
/// its field, as the canonical layout has it. The `with` of a replace may
/// start deeper: exec aligns its first line to the target, so the same
/// extra spaces before every value line give the same new lines.
fn values_keep_their_indent(body: &[String], replace: bool) -> bool {
    let lead = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let mut at = 0;
    while at < body.len() {
        let open = &body[at];
        at += 1;
        if !is_field_open(open) || open.trim() == "to {" {
            continue;
        }
        let closer = format!("{}}}", " ".repeat(lead(open)));
        let Some(end) = body[at..].iter().position(|line| *line == closer) else {
            return false;
        };
        let shallowest = body[at..at + end]
            .iter()
            .filter(|line| !only_spaces(line))
            .map(|line| lead(line))
            .min();
        let aligned = replace && open.trim() == "with {";
        let margin = lead(open) + 2;
        if shallowest.is_some_and(|indent| indent != margin && !(aligned && indent > margin)) {
            return false;
        }
        at += end + 1;
    }
    true
}

/// The error carries the canonical print, so the agent can send it back.
/// The print writes a `with` of one line in the one-line form, and the
/// source may hold that line in a block (`check_form`), so the walk keeps
/// one position in each text.
fn check_canonical(source: &str, program: &Program) -> Result<(), Diagnostic> {
    let printed = program.to_string();
    let expected: Vec<&str> = printed.split('\n').collect();
    let actual: Vec<&str> = source.split('\n').collect();
    let (mut at_want, mut index) = (0, 0);
    let fields = one_line_fields(&expected);
    while at_want < expected.len() || index < actual.len() {
        let (want, found) = (expected.get(at_want).copied(), actual.get(index).copied());
        if want == found || (want == Some("") && found.is_some_and(only_spaces)) {
            (at_want, index) = (at_want + 1, index + 1);
            continue;
        }
        if want.is_some_and(|line| one_line_block(line, &actual[index..])) {
            (at_want, index) = (at_want + 1, index + 3);
            continue;
        }
        // A field on one line holds no text before its name: its indent is only layout.
        if fields.get(at_want) == Some(&true)
            && want
                .zip(found)
                .is_some_and(|(want, found)| found.trim_start_matches(' ') == want.trim_start())
        {
            (at_want, index) = (at_want + 1, index + 1);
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

/// True when `want` is a printed `with { TEXT }` and `rest` starts with the
/// block of that one line: `with {`, TEXT with two more spaces, and `}`.
fn one_line_block(want: &str, rest: &[&str]) -> bool {
    let field = want.trim_start();
    let indent = &want[..want.len() - field.len()];
    let Some(text) = field
        .strip_prefix("with { ")
        .and_then(|body| body.strip_suffix(" }"))
    else {
        return false;
    };
    let block = [
        format!("{indent}with {{"),
        format!("{indent}  {text}"),
        format!("{indent}}}"),
    ];
    !text.is_empty() && rest.len() >= 3 && rest[..3] == block
}

/// For each line of a print, true when it is a field on one line, as in
/// `  where { x }`. The lines of a value block are text, so they are not;
/// the fields in a `to` block are.
fn one_line_fields(lines: &[&str]) -> Vec<bool> {
    let mut rows = vec![false; lines.len()];
    let mut close: Option<String> = None;
    for (at, line) in lines.iter().enumerate() {
        let body = line.trim_start();
        let indent = &line[..line.len() - body.len()];
        if let Some(end) = &close {
            if line == end {
                close = None;
            }
            continue;
        }
        if is_field_open(line) && body != "to {" {
            close = Some(format!("{indent}}}"));
            continue;
        }
        rows[at] = !indent.is_empty()
            && body.ends_with('}')
            && body
                .split_once(" {")
                .is_some_and(|(name, _)| FIELD_NAMES.contains(&name));
    }
    rows
}

/// The short fix for the first line where the source differs from the print.
fn layout_label(want: Option<&str>, found: Option<&str>) -> String {
    match (want, found) {
        (Some(""), None) => "end the program with a line end".to_string(),
        (None, _) => "remove this empty line".to_string(),
        (Some(want), Some(found)) if found.trim().is_empty() && want.is_empty() => {
            "remove the spaces from this empty line".to_string()
        }
        (Some(_), Some(found)) if found.trim().is_empty() => "remove this empty line".to_string(),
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

/// A field that opens a block, as in `with {`, even with no indent.
fn is_field_open(raw: &str) -> bool {
    let Some(word) = raw.trim_end().strip_suffix(" {") else {
        return false;
    };
    FIELD_NAMES.contains(&word.trim_start().to_ascii_lowercase().as_str())
}

struct Parser<'source> {
    lines: Vec<&'source str>,
    index: usize,
    verb: &'static str,
    open_line: usize,
    /// True when the parser read the closing `}` of the statement, so an
    /// error after that point leaves the cursor at the next statement.
    closed: bool,
    bad_indent: bool,
    /// Value lines read as written: their index and the margin they lack.
    repaired: Vec<(usize, usize)>,
    /// True when an insert read a `with` line as written.
    as_written: bool,
    notes: Vec<String>,
    /// The lines that tx read in a slip of their braces, with the program line.
    fixes: Vec<(usize, Option<String>)>,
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
        if self.closed {
            return;
        }
        let raised = self.lines[self.index - 1];
        // Only the statement's own `}` (column 0) ends it; a block closer is indented.
        if raised == "}" {
            return;
        }
        // A header inside a statement means that the close line is missing.
        if self.index - 1 > start && is_header(raised) {
            self.index -= 1;
            return;
        }
        while let Some(raw) = self.lines.get(self.index) {
            if *raw == "}" {
                self.index += 1;
                return;
            }
            if is_header(raw) {
                return;
            }
            let lead = &raw[..raw.len() - raw.trim_start().len()];
            if lead.contains('\t') || lead.len() % 2 == 1 {
                self.bad_indent = true;
            }
            self.index += 1;
        }
    }

    fn statement(&mut self) -> Result<Statement, Diagnostic> {
        let number = self.index + 1;
        let raw = self.lines[self.index];
        self.index += 1;
        self.closed = false;
        self.as_written = false;
        self.verb = header_verb(number, raw)?;
        self.open_line = number;
        match self.body(number) {
            Ok(statement) => Ok(statement),
            Err(error) => Err(error.with_form(Help::Form(self.verb))),
        }
    }

    fn body(&mut self, number: usize) -> Result<Statement, Diagnostic> {
        let (fields, close) = self.read_fields(0)?;
        self.closed = true;
        let mut reader = Reader::new(fields, self.verb, false, close);
        let mut verb = match self.verb {
            "replace" => reader.replace()?,
            "delete" => reader.delete()?,
            "insert" => reader.insert()?,
            "move" => reader.move_verb()?,
            "create" => reader.create()?,
            _ => reader.sub()?,
        };
        reader.finish()?;
        if let Verb::Insert { as_written, .. } = &mut verb {
            *as_written = self.as_written;
        }
        Ok(Statement { line: number, verb })
    }

    /// Read fields down to their closing `}`. `depth` is 0 in a statement
    /// and 1 in a `to` field. Returns the fields and the line of the `}`.
    fn read_fields(&mut self, depth: usize) -> Result<(Vec<Field>, usize), Diagnostic> {
        let mut fields = Vec::new();
        loop {
            let Some(raw) = self.lines.get(self.index).copied() else {
                return Err(Diagnostic::new(
                    self.open_line,
                    format!("{} statement has no closing `}}`", self.verb),
                )
                .label("this statement never closes")
                .help("write `}` on its own line after the last field"));
            };
            self.index += 1;
            let number = self.index;
            if raw.trim().is_empty() {
                return Err(Diagnostic::new(
                    number,
                    format!("empty line inside a {} statement", self.verb),
                )
                .help("remove this empty line; an empty line of a value goes in a block"));
            }
            if is_header(raw) && !is_field_open(raw)
                || verb_entry(&raw.trim().trim_end_matches('{').trim().to_ascii_lowercase())
                    .is_some()
                    && raw.trim_end().ends_with('{')
            {
                return Err(Diagnostic::new(
                    number,
                    format!("a statement starts inside a {} statement", self.verb),
                )
                .help(format!(
                    "write `}}` on its own line before this line, to close the {} statement",
                    self.verb
                )));
            }
            let repair = repair_head(raw, self.lines.get(self.index).copied());
            let raw = repair.as_ref().map_or(raw, |repair| repair.line.as_str());
            let head = read_head(number, raw).map_err(|error| error.deepen(2 * depth))?;
            if let Some(Repair {
                line,
                note,
                drop_next,
            }) = repair
            {
                self.fixes.push((number, Some(line)));
                self.notes.push(format!("line {number}: {note}"));
                if drop_next {
                    self.fixes.push((number + 1, None));
                    self.index += 1;
                }
            }
            if matches!(head, Head::Close) {
                return Ok((fields, number));
            }
            let field = self.field(head, number, depth);
            fields.push(field.map_err(|error| error.deepen(2 * depth))?);
        }
    }

    fn field(&mut self, head: Head, number: usize, depth: usize) -> Result<Field, Diagnostic> {
        let (name, indent, inline) = match head {
            Head::Inline {
                name,
                indent,
                value,
            } => (name, indent, Some(value)),
            Head::Open { name, indent } => (name, indent, None),
            Head::Close => return Err(Diagnostic::new(number, "a `}` closes no field")),
        };
        if indent != 2 * (depth + 1) {
            self.bad_indent = true;
        }
        let mut field = Field {
            name,
            line: number,
            block: inline.is_none(),
            values: Vec::new(),
            inner: Vec::new(),
            close: number,
        };
        if name == "to" {
            if inline.is_some() || depth > 0 {
                return Err(to_error(number));
            }
            (field.inner, field.close) = self.read_fields(depth + 1)?;
            return Ok(field);
        }
        field.values = if let Some(value) = inline {
            vec![value]
        } else {
            let indent = self.block_indent(indent, 2 * (depth + 1));
            self.block_values(name, number, indent)?
        };
        // `sub` reads its `with` as one replacement text, not as lines.
        let lines = name == "with" && self.verb != "sub";
        check_form(number, name, field.block, lines, &field.values)?;
        Ok(field)
    }

    /// The indent of a block whose head has a wrong indent: the one of the
    /// two whose `}` comes first. A head with the right indent keeps it.
    fn block_indent(&self, actual: usize, expected: usize) -> usize {
        if actual == expected {
            return actual;
        }
        let actual_closer = " ".repeat(actual) + "}";
        let expected_closer = " ".repeat(expected) + "}";
        for raw in &self.lines[self.index..] {
            if *raw == expected_closer {
                return expected;
            }
            if *raw == actual_closer {
                return actual;
            }
        }
        actual
    }

    /// The value lines of a block, down to its `}` at the indent of the
    /// field. Each value line has two spaces more than the field.
    fn block_values(
        &mut self,
        name: &str,
        number: usize,
        indent: usize,
    ) -> Result<Vec<String>, Diagnostic> {
        let closer = format!("{}}}", " ".repeat(indent));
        let margin = " ".repeat(indent + 2);
        let unclosed = Diagnostic::new(number, format!("`{name} {{` has no closing `}}`"))
            .at(format!("{name} {{"))
            .label("this block never closes")
            .help(format!(
                "write `}}` after the last value line, with the indent of `{name}`"
            ));
        let mut values = Vec::new();
        let mut loose = Vec::new();
        let mut carried = false;
        let mut found_closer = false;
        while let Some(raw) = self.lines.get(self.index).copied() {
            self.index += 1;
            if raw.trim_end() == closer {
                found_closer = true;
                break;
            }
            if only_spaces(raw) && raw.len() <= margin.len() {
                values.push(String::new());
            } else if let Some(text) = raw.strip_prefix(margin.as_str()) {
                carried = true;
                values.push(text.to_string());
            } else if (raw.trim() == "}" && !lead_of(raw).starts_with('\t')) || is_header(raw) {
                break;
            } else {
                loose.push(self.index);
                values.push(raw.to_string());
            }
        }
        // Raw lines may come as written in replace, create and insert. Replace
        // aligns them to its target. An insert keeps their depth, so the
        // executor checks it against the place (see `Verb::Insert`).
        let may_be_loose = name == "with" && matches!(self.verb, "replace" | "create" | "insert");
        let refused = if may_be_loose {
            self.refused_loose(&loose, carried)
        } else {
            loose.first().copied()
        };
        if let Some(line) = refused {
            self.bad_indent = true;
            return Err(Diagnostic::new(
                line,
                format!("a line of the value of `{name}` has too little indent"),
            )
            .help(format!(
                "start each value line with {} spaces, two more than `{name}`",
                indent + 2
            )));
        }
        if !found_closer && !self.margin_closer(name, number, indent, &mut values) {
            return Err(unclosed);
        }
        self.keep_loose(name, &loose, margin.len());
        if values.is_empty() {
            return Err(Diagnostic::new(number, format!("`{name} {{` has no value"))
                .at(format!("{name} {{"))
                .label("this block is empty")
                .help(format!(
                    "write the value between the braces; write `{name} {{ }}` for an empty value"
                )));
        }
        Ok(values)
    }
}

/// True when no line closes a brace that the lines before it did not open.
fn braces_balance(values: &[String]) -> bool {
    let mut depth = 0_usize;
    for value in values {
        for letter in value.chars() {
            match letter {
                '{' => depth += 1,
                '}' => {
                    let Some(rest) = depth.checked_sub(1) else {
                        return false;
                    };
                    depth = rest;
                }
                _ => {}
            }
        }
    }
    depth == 0
}

/// The text before the first non-space, non-tab character of a line.
fn lead_of(raw: &str) -> &str {
    &raw[..raw.len() - raw.trim_start().len()]
}

impl Parser<'_> {
    /// The first value line that must stay refused. A line without the
    /// margin is text pasted as written only when no value line has the
    /// margin: next to margined lines it may be absolute to the file or
    /// relative to the block. A tab starts it, or column 0. A line that
    /// starts with spaces short of the margin may be a margin with a slip:
    /// it is text only when some line starts with a tab or at column 0.
    /// The first line of an insert must start with a tab: its depth is the
    /// only guide to the place, and a line at column 0 may mean column 0.
    fn refused_loose(&self, loose: &[usize], margined: bool) -> Option<usize> {
        if margined {
            return loose.first().copied();
        }
        let lead = |number: &usize| lead_of(self.lines[number - 1]);
        let tabbed = |number: &usize| {
            let lead = lead(number);
            lead.starts_with('\t') && !lead.contains(' ')
        };
        let flush = |number: &usize| lead(number).is_empty() || tabbed(number);
        // A block of one lone `}` may be a closer with a slip, not a value.
        if let [only] = loose
            && self.lines[only - 1].trim() == "}"
        {
            return Some(*only);
        }
        if self.verb == "insert" {
            let first = loose.first().copied();
            if first.is_some_and(|number| !tabbed(&number)) {
                return first;
            }
        }
        let flush_somewhere = loose.iter().any(flush);
        loose.iter().copied().find(|number| {
            self.lines[number - 1].trim().is_empty() || (!flush(number) && !flush_somewhere)
        })
    }

    /// A block whose `}` has the margin of the value, right before the `}`
    /// of the statement, as in `with {`, a value, `    }`, `}`. A writer who
    /// does this also indents the value lines two spaces too far. The line is
    /// the closer when the other value lines have balanced braces (with it
    /// they would have one `}` too many) and each one has the deeper margin.
    /// Then the statement's `}` is left for the caller. Any other reading
    /// stays an error.
    fn margin_closer(
        &mut self,
        name: &str,
        number: usize,
        indent: usize,
        values: &mut Vec<String>,
    ) -> bool {
        let Some(last) = self.index.checked_sub(2) else {
            return false;
        };
        let margin_closer = format!("{}}}", " ".repeat(indent + 2));
        let statement_close = self.lines.get(self.index - 1).copied() == Some("}");
        let adds = matches!(self.verb, "insert" | "create");
        if !adds || indent != 2 || !statement_close || self.lines[last] != margin_closer {
            return false;
        }
        let rest = &values[..values.len() - 1];
        let deeper = |value: &String| value.is_empty() || value.starts_with("  ");
        if rest.is_empty() || !braces_balance(rest) || !rest.iter().all(deeper) {
            return false;
        }
        values.pop();
        for (at, value) in values.iter_mut().enumerate() {
            if !value.is_empty() {
                value.drain(..2);
                self.fixes.push((
                    number + 1 + at,
                    Some(self.lines[number + at][2..].to_string()),
                ));
            }
        }
        self.index -= 1;
        self.fixes
            .push((last + 1, Some(format!("{}}}", " ".repeat(indent)))));
        self.notes.push(format!(
            "line {}: tx took this `}}` as the end of `{name}`, and read the value lines with a margin of {} spaces, two more than the `}}`",
            last + 1,
            indent + 4
        ));
        true
    }

    /// Remember the lines that tx kept as written, and say so in a note.
    fn keep_loose(&mut self, name: &str, loose: &[usize], width: usize) {
        let Some(first) = loose.first() else {
            return;
        };
        self.as_written |= self.verb == "insert" && name == "with";
        for number in loose {
            self.repaired.push((number - 1, width));
        }
        let lines = if loose.len() == 1 { "line" } else { "lines" };
        self.notes.push(format!(
            "tx kept {} {lines} of `{name}` as written, from line {first}: they lack the margin of {width} spaces",
            loose.len()
        ));
    }

    /// The source with the margin put back before each line kept as written.
    fn restore_margins<'text>(&self, source: &'text str) -> std::borrow::Cow<'text, str> {
        if self.repaired.is_empty() {
            return std::borrow::Cow::Borrowed(source);
        }
        let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
        for (at, width) in &self.repaired {
            lines[*at].insert_str(0, &" ".repeat(*width));
        }
        std::borrow::Cow::Owned(lines.join("\n"))
    }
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
