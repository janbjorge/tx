//! Run a `tx exec` program as one atomic transaction.
//!
//! Every statement resolves against the buffers as they stand before the
//! program. The transaction applies ops one after another, and each later
//! op rebases over the earlier ops of the same transaction. Inserts run first and
//! each range edit follows, from the bottom of a file to the top. All ops
//! carry the pre-program version, so the rebase keeps the coordinates of
//! the plan valid. An insert at the edge of a range shifts that range and
//! never conflicts with it. Ops further down the file never move ops
//! further up. A move splits into a delete and an insert for this reason.

#![expect(
    clippy::result_large_err,
    reason = "a failure exists only on the error path; boxing it adds noise to every planning step"
)]

use crate::align::{align, describe_indent, indent_of, strip_margin};
use crate::edit::{EditOp, StagedTx, format_conflict};
use crate::store::{FileStore, state_dir_refusal};
use crate::sub::{SubRun, push_changed_line, read_replacement};
use crate::workspace::Workspace;
use regex::Regex;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tx_domain::block::{BlockKind as DomainKind, select_block};
use tx_domain::buffer::{Buffer, ConflictError};
use tx_domain::protocol::{Event, Response};
use tx_lang::{
    BlockKind, Diagnostic, FileRef, Place, Program, Scope, Statement, Target, Verb,
    render_with_notes,
};

/// Longest list of line numbers that an error prints.
const LISTED_LINES_CAP: usize = 10;

/// Most lines that a `where` near match lists.
const NEAR_LINES_CAP: usize = 5;

#[derive(Clone)]
struct Origin {
    statement: usize,
    verb: &'static str,
    path: String,
    rel: PathBuf,
}

/// Lines `start..=end` that an edit replaces or deletes.
struct RangeEdit {
    origin: Origin,
    start: usize,
    end: usize,
    lines: Vec<String>,
    /// A `sub` line that has a match but no change. It claims the line for
    /// the overlap check and is never staged.
    claim_only: bool,
    /// The note that the reply shows below the report line of the edit.
    note: Option<String>,
}

/// The gap before line `at` that an edit fills. `at` is one past the
/// last line for the end of the file.
struct GapEdit {
    origin: Origin,
    at: usize,
    /// The gap is `after last line` of an empty file. It follows a
    /// `before first line` gap at the same `at`.
    empty_tail: bool,
    /// The note that the reply shows below the report line of an insert.
    note: Option<String>,
    lines: Vec<String>,
}

#[derive(Default)]
struct Plan {
    ranges: Vec<RangeEdit>,
    gaps: Vec<GapEdit>,
    /// A note for each line that tx took for an ambiguous `where`, with its statement line.
    picks: Vec<(usize, String)>,
}

/// A failed statement. The diagnostic has no span yet when `mark` is set:
/// `resolve` finds the marked text in the program line.
struct Failure {
    code: i32,
    path: Option<String>,
    diagnostic: Diagnostic,
    mark: Option<Mark>,
}

/// Text of a program line that the carets mark.
struct Mark {
    /// Text that must precede the marked text. The carets skip it.
    before: String,
    text: String,
}

impl Mark {
    /// Character start and length of the first whole-word match.
    fn find_in(&self, line: &str) -> Option<(usize, usize)> {
        // The value of a block field is alone on its line: no text precedes it.
        for before in [self.before.as_str(), ""] {
            let needle = format!("{before}{}", self.text);
            for (byte, _) in line.match_indices(&needle) {
                let after = line[byte + needle.len()..].chars().next();
                if after.is_none_or(|letter| letter.is_whitespace() || letter == '@') {
                    let start = line[..byte].chars().count() + before.chars().count();
                    return Some((start, self.text.chars().count()));
                }
            }
        }
        None
    }
}

impl Failure {
    fn new(code: i32, path: Option<&str>, diagnostic: Diagnostic) -> Self {
        Self {
            code,
            path: path.map(str::to_string),
            diagnostic,
            mark: None,
        }
    }

    fn marked(mut self, before: impl Into<String>, text: impl Into<String>) -> Self {
        self.mark = Some(Mark {
            before: before.into(),
            text: text.into(),
        });
        self
    }

    /// Mark the value of a field, in its one-line form or its block form.
    fn marked_field(self, name: &str, text: impl Into<String>) -> Self {
        self.marked(format!("{name} {{ "), text)
    }

    /// Mark the version of a file, or its path when it has no version.
    fn marked_file(self, file: &FileRef) -> Self {
        match file.version {
            Some(version) => self.marked("", format!("@v{version}")),
            None => self.marked_path(&file.path),
        }
    }

    fn marked_path(self, path: &str) -> Self {
        self.marked(" ", path)
    }

    fn resolve(self, source: &str) -> Diagnostic {
        let Self {
            diagnostic, mark, ..
        } = self;
        let text = source
            .split('\n')
            .nth(diagnostic.line.saturating_sub(1))
            .unwrap_or("");
        let span = mark.and_then(|mark| mark.find_in(text));
        let diagnostic = match span {
            Some((start, len)) => diagnostic.span(start, len),
            None => diagnostic,
        };
        diagnostic.with_source(source)
    }
}

/// A failure from an `edit.rs` text: its first line is the headline and
/// the rest are lines of the file.
fn text_failure(line: usize, (code, text, path): (i32, String, Option<String>)) -> Failure {
    let mut rows = text.lines();
    let headline = rows.next().unwrap_or("").trim();
    let rest: Vec<&str> = rows.collect();
    let mut diagnostic = Diagnostic::new(line, headline);
    if !rest.is_empty() {
        diagnostic = diagnostic
            .note("the lines of the file now")
            .note_lines(rest)
            .help("write the statement again from these lines, with the version in the header");
    }
    Failure::new(code, path.as_deref(), diagnostic)
}

fn path_failure(line: usize, file: &FileRef, reason: &str) -> Failure {
    let diagnostic = Diagnostic::new(line, reason.trim())
        .note("a path is relative to the workspace root")
        .help("write a path below the workspace root");
    Failure::new(3, None, diagnostic).marked_path(&file.path)
}

fn missing_file(line: usize, file: &FileRef) -> Failure {
    let mut diagnostic = Diagnostic::new(line, format!("file {} does not exist", file.path))
        .note("a path is relative to the workspace root");
    if file.path.contains(char::is_whitespace) {
        diagnostic = diagnostic.note(
            "a path can hold spaces: to name several files, write one path on each line of a block",
        );
    }
    Failure::new(3, None, diagnostic).marked_path(&file.path)
}

fn unloadable_file(line: usize, file: &FileRef, reason: &str) -> Failure {
    let diagnostic =
        Diagnostic::new(line, format!("file {} cannot be loaded", file.path)).note(reason.trim());
    Failure::new(3, None, diagnostic).marked_path(&file.path)
}

/// An anchor field (`first` or `last`) whose text is not in its file line.
struct Anchor<'a> {
    name: &'static str,
    text: &'a str,
    /// The line of the file that must contain the text.
    number: usize,
    /// The program line of the anchor.
    line: usize,
}

/// The program lines of the fields of one statement. The printed form of
/// a statement is its source, so its rows give the program line of each
/// field, for the one-line form and for the block form.
struct Layout {
    first: usize,
    rows: Vec<String>,
    /// The notes of the lines that tx took for an ambiguous `where`.
    picks: std::cell::RefCell<Vec<String>>,
}

impl Layout {
    fn new(statement: &Statement) -> Self {
        let one = Program {
            statements: vec![statement.clone()],
        };
        Self {
            first: statement.line,
            rows: one.to_string().lines().map(str::to_string).collect(),
            picks: std::cell::RefCell::default(),
        }
    }

    /// The program line of the field `name` that has `indent` spaces, from
    /// the program line `from` on.
    fn field(&self, name: &str, indent: usize, from: usize) -> usize {
        let head = format!("{:indent$}{name} {{", "");
        for (offset, row) in self.rows.iter().enumerate() {
            if self.first + offset >= from && row.starts_with(&head) {
                return self.first + offset;
            }
        }
        from
    }

    /// Keep a note for a line that tx took for an ambiguous `where`.
    fn pick(&self, note: String) {
        let mut picks = self.picks.borrow_mut();
        if !picks.contains(&note) {
            picks.push(note);
        }
    }

    fn is_block(&self, line: usize) -> bool {
        let row = self.rows.get(line - self.first);
        row.is_some_and(|row| row.ends_with('{'))
    }

    /// The program line of the one value of a field: the field line in the
    /// one-line form, the line below it in the block form.
    fn value(&self, name: &str, indent: usize, from: usize) -> usize {
        let line = self.field(name, indent, from);
        if self.is_block(line) { line + 1 } else { line }
    }

    /// The program line of path `index` of the `file` field.
    fn path(&self, indent: usize, from: usize, index: usize) -> usize {
        let line = self.field("file", indent, from);
        if self.is_block(line) {
            line + 1 + index
        } else {
            line
        }
    }
}

/// One file of one statement, with the buffer before the program.
/// `file_line` is the program line that names the file. `prefix` is `to `
/// for the destination of a `move`.
struct Site<'a> {
    statement: usize,
    file: &'a FileRef,
    file_line: usize,
    prefix: &'static str,
    layout: &'a Layout,
    rel: PathBuf,
    buf: &'a Buffer,
}

impl Site<'_> {
    fn origin(&self, verb: &'static str) -> Origin {
        Origin {
            statement: self.statement,
            verb,
            path: self.file.path.clone(),
            rel: self.rel.clone(),
        }
    }

    fn range_edit(
        &self,
        verb: &'static str,
        (start, end): (usize, usize),
        lines: Vec<String>,
    ) -> RangeEdit {
        RangeEdit {
            origin: self.origin(verb),
            start,
            end,
            lines,
            claim_only: false,
            note: None,
        }
    }

    fn gap_edit(
        &self,
        verb: &'static str,
        (place, at): (&Place, usize),
        lines: Vec<String>,
    ) -> GapEdit {
        GapEdit {
            origin: self.origin(verb),
            at,
            empty_tail: matches!(place, Place::AfterLastLine) && self.buf.lines.is_empty(),
            note: None,
            lines,
        }
    }

    /// Check the depth of new lines that `insert` kept as written. They keep
    /// their depth, so the first one needs the tabs of the line next to the
    /// place, or one more after a line that opens a block. The parser passes
    /// only a first line that starts with a tab.
    fn check_written_depth(
        &self,
        place: &Place,
        head: usize,
        edit: &GapEdit,
    ) -> Result<(), Failure> {
        let Some(skipped) = edit.lines.iter().position(|line| !line.trim().is_empty()) else {
            return Ok(());
        };
        let lead = indent_of(&edit.lines[skipped]);
        let after = matches!(place, Place::After(_) | Place::AfterLastLine);
        let number = if after { edit.at - 1 } else { edit.at };
        let anchor = number
            .checked_sub(1)
            .and_then(|index| self.buf.lines.get(index))
            .filter(|line| !line.trim().is_empty());
        let depth = anchor
            .map(|line| indent_of(line))
            .filter(|lead| lead.bytes().all(|byte| byte == b'\t'))
            .map(str::len);
        let opens = anchor.is_some_and(|line| line.trim_end().ends_with(['{', '(', '[', ':']));
        let tabbed = lead.bytes().all(|byte| byte == b'\t');
        if tabbed
            && depth.is_some_and(|wanted| {
                lead.len() == wanted || (after && opens && lead.len() == wanted + 1)
            })
        {
            return Ok(());
        }
        let label = match depth {
            Some(wanted) => format!(
                "this line has {} tabs: line {number}, next to the place, has {wanted}",
                lead.len()
            ),
            None => format!("tx cannot compare this line with line {number}, next to the place"),
        };
        let diagnostic = Diagnostic::new(
            self.field_line("with", head) + skipped,
            "a line of the value of `with` has too little indent",
        )
        .label(label)
        .help("start each value line with 4 spaces, two more than `with`");
        Err(self.reject(diagnostic))
    }

    /// Normalize the new lines of an `insert` next to a target, in order: drop
    /// a tab margin (`strip_margin`), drop a two-space slip
    /// (`drop_margin_slip`), and add the indent of the first target line when
    /// the writer gave the first new line none (`align`). The fixes are
    /// independent, so a writer can make more than one mistake at once.
    fn align_insert(
        &self,
        place: &Place,
        head: usize,
        as_written: bool,
        edit: &mut GapEdit,
    ) -> Result<(), Failure> {
        if as_written {
            self.check_written_depth(place, head, edit)?;
        }
        // Text in a string may start with spaces in a file indented with tabs: an insert
        // drops shared spaces only when a tab follows them on some line.
        if let Some(inner) = strip_margin(self.tabbed(), &edit.lines)
            && inner.iter().any(|line| line.starts_with('\t'))
        {
            edit.lines = inner;
            edit.note = Some(
                "tx dropped the spaces before every new line: the file indents with tabs"
                    .to_string(),
            );
        }
        // A slip and a dropped base indent are two mistakes a writer can make
        // at once, so the align step below sees the slipped lines too.
        self.drop_margin_slip(edit);
        let (Place::Before(target) | Place::After(target)) = place else {
            return Ok(());
        };
        let first = edit.lines.iter().find(|line| !line.trim().is_empty());
        if first.is_some_and(|line| !indent_of(line).is_empty()) {
            return Ok(());
        }
        let number = self.target(target, head)?.0;
        // The shift only adds an indent, so `align` cannot fail here.
        if let Ok(Some(done)) = align(&self.buf.lines[number - 1], &edit.lines) {
            edit.note = Some(done.note(number));
            edit.lines = done.lines;
        }
        Ok(())
    }

    /// A writer who puts a block value 4 spaces past its field, not 2, gives
    /// every new line 2 spaces too many. In a file indented by 4 spaces (every
    /// indent a multiple of 4), a first line 2 or 6 spaces deeper than the line
    /// above the place is no nesting step, so tx moves all new lines 2 spaces
    /// left. Left alone: 2 deeper after a line that opens a block (the writer
    /// may mean a step of 2) or after a list item (2 deeper lines up with its
    /// text), and lines with less than 2 spaces. Returns true when it moved
    /// the lines.
    fn drop_margin_slip(&self, edit: &mut GapEdit) -> bool {
        let blank = |line: &String| line.trim().is_empty();
        let Some(first) = edit.lines.iter().find(|line| !blank(line)) else {
            return false;
        };
        let Some(above) = self.buf.lines[..edit.at - 1]
            .iter()
            .rev()
            .find(|line| !blank(line))
        else {
            return false;
        };
        let spaces = |line: &str| line.len() - line.trim_start_matches(' ').len();
        // The rule counts spaces. A tab anywhere in the leading white space
        // makes the indent mixed, which the tab rules own instead.
        let has_tab = |line: &str| line.trim_start_matches(' ').starts_with('\t');
        if has_tab(first) || has_tab(above) || self.tabbed() {
            return false;
        }
        let indents: Vec<usize> = self
            .buf
            .lines
            .iter()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('*'))
            .map(|line| spaces(line))
            .filter(|&count| count > 0)
            .collect();
        let unit = indents.iter().min().copied();
        let opens = above.trim_end().ends_with(['{', '(', '[', ':'])
            || above.trim_start().starts_with("- ");
        let deeper = spaces(first).checked_sub(spaces(above));
        let slip = matches!(deeper, Some(6)) || (matches!(deeper, Some(2)) && !opens);
        if unit != Some(4) || indents.iter().any(|count| count % 4 != 0) || !slip {
            return false;
        }
        if edit
            .lines
            .iter()
            .any(|line| !blank(line) && !line.starts_with("  "))
        {
            return false;
        }
        let mut moved = 0;
        for line in &mut edit.lines {
            if !blank(line) {
                line.drain(..2);
                moved += 1;
            }
        }
        let plural = if moved == 1 { "" } else { "s" };
        edit.note = Some(format!(
            "tx moved {moved} new line{plural} 2 spaces left: the file indents by 4 spaces, and the first new line was {} deeper than the line above",
            deeper.unwrap_or_default()
        ));
        true
    }

    /// True when more lines of the file start with a tab than with a space.
    fn tabbed(&self) -> bool {
        let starts = |letter: char| {
            self.buf
                .lines
                .iter()
                .filter(|line| line.starts_with(letter))
                .count()
        };
        starts('\t') > starts(' ')
    }

    /// Give the new lines of a `replace` the indent of its first target line.
    fn align_edit(&self, edit: &mut RangeEdit) -> Result<(), Failure> {
        let number = edit.start;
        let target_line = &self.buf.lines[number - 1];
        match align(target_line, &edit.lines) {
            Ok(None) => Ok(()),
            Ok(Some(done)) => {
                edit.note = Some(done.note(number));
                edit.lines = done.lines;
                Ok(())
            }
            Err(reason) => {
                let indent = describe_indent(indent_of(target_line));
                let diagnostic = Diagnostic::new(
                    self.layout.value("with", 2, self.statement),
                    format!(
                        "`with` does not fit the indent of line {number} in {}",
                        self.tag()
                    ),
                )
                .label(reason)
                .help(format!(
                    "write the new lines with the indent of line {number}: {indent}"
                ));
                Err(self.reject(diagnostic))
            }
        }
    }

    fn reject(&self, diagnostic: Diagnostic) -> Failure {
        Failure::new(2, Some(&self.file.path), diagnostic)
    }

    fn conflict(&self, conflict: ConflictError) -> Failure {
        let failure = text_failure(
            self.file_line,
            format_conflict(&self.buf.rel_path, conflict),
        );
        failure.marked_file(self.file)
    }

    fn tag(&self) -> String {
        format!("{}@v{}", self.file.path, self.buf.version)
    }

    /// The spaces before the fields of the statement: a `to` block is deeper.
    fn indent(&self) -> usize {
        if self.prefix.is_empty() { 2 } else { 4 }
    }

    /// The program line of the value of a field below the head `head`.
    fn field_line(&self, name: &str, head: usize) -> usize {
        self.layout.value(name, self.indent(), head)
    }

    /// A field as an error shows it, with its block when it is in `to`.
    fn quote(&self, name: &str, text: &str) -> String {
        let to = if self.prefix.is_empty() {
            ""
        } else {
            " of `to`"
        };
        if text.is_empty() {
            return format!("`{name} {{ }}`{to}");
        }
        format!("`{name} {{ {text} }}`{to}")
    }

    fn locate(&self, name: &'static str, where_text: &str, line: usize) -> Result<usize, Failure> {
        let mut hits = Vec::new();
        for (index, text) in self.buf.lines.iter().enumerate() {
            if text.contains(where_text) {
                hits.push(index + 1);
            }
        }
        let quoted = self.quote(name, where_text);
        if let Some(number) = self.whole_line(where_text, &hits) {
            self.layout.pick(format!(
                "tx took line {number} for {quoted}: it is the only line with exactly this text"
            ));
            return Ok(number);
        }
        let diagnostic = match hits.as_slice() {
            [only] => return Ok(*only),
            [] => self.no_line(&quoted, where_text, line),
            _ => Diagnostic::new(
                line,
                format!("{quoted} locates {} lines of {}", hits.len(), self.tag()),
            )
            .label("must locate exactly 1 line")
            .note("the lines that contain it")
            .note_lines(list_lines(&self.buf.lines, &hits))
            .help("write text that only one of these lines contains"),
        };
        Err(self.reject(diagnostic).marked_field(name, where_text))
    }

    /// The one of several `hits` that has exactly the `where` text, apart from the
    /// spaces at its edges: the writer copied that whole line. `None` in doubt.
    fn whole_line(&self, where_text: &str, hits: &[usize]) -> Option<usize> {
        let wanted = where_text.trim();
        if hits.len() < 2 || wanted.is_empty() {
            return None;
        }
        let mut found = None;
        for &number in hits {
            if self.buf.lines[number - 1].trim() != wanted {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(number);
        }
        found
    }

    /// The diagnostic for a `where` that located no line.
    fn no_line(&self, quoted: &str, where_text: &str, line: usize) -> Diagnostic {
        let head = Diagnostic::new(line, format!("{quoted} locates no line of {}", self.tag()))
            .label("no line contains this text");
        let near = self.near_lines(where_text);
        if near.is_empty() {
            return head
                .note("the text is literal and case-sensitive")
                .help("write text that one line of the file contains");
        }
        head.note("these lines contain it with a different case or spacing")
            .note_lines(list_lines(&self.buf.lines, &near))
            .help("write the text as the line has it")
    }

    /// Numbers of the lines that match the text without case and spacing.
    fn near_lines(&self, where_text: &str) -> Vec<usize> {
        let wanted = fold(where_text);
        let mut near = Vec::new();
        for (index, text) in self.buf.lines.iter().enumerate() {
            if near.len() == NEAR_LINES_CAP {
                break;
            }
            if !wanted.is_empty() && fold(text).contains(&wanted) {
                near.push(index + 1);
            }
        }
        near
    }

    /// The lines from the one line that `from` locates down to the line
    /// above the first line below it that contains the `until` text.
    fn region(&self, (from, until): (&str, &str), head: usize) -> Result<(usize, usize), Failure> {
        let start = self.locate("from", from, self.field_line("from", head))?;
        for (index, text) in self.buf.lines.iter().enumerate().skip(start) {
            if text.contains(until) {
                return Ok((start, index));
            }
        }
        Err(self.no_region_end(until, start, self.field_line("until", head)))
    }

    fn no_region_end(&self, until: &str, start: usize, line: usize) -> Failure {
        let quoted = self.quote("until", until);
        let mut above = Vec::new();
        for (index, text) in self.buf.lines.iter().take(start).enumerate() {
            if text.contains(until) {
                above.push(index + 1);
            }
        }
        let head = Diagnostic::new(
            line,
            format!(
                "{quoted} locates no line below line {start} of {}",
                self.tag()
            ),
        )
        .label("no line below the `from` line contains this text");
        let diagnostic = if above.is_empty() {
            head.note("the text is literal and case-sensitive")
        } else {
            head.note(format!(
                "these lines contain it, but they are not below line {start}"
            ))
            .note_lines(list_lines(&self.buf.lines, &above))
        };
        let help = format!("write text that a line below line {start} contains");
        self.reject(diagnostic.help(help))
            .marked_field("until", until)
    }

    fn span(
        &self,
        (start, end): (usize, usize),
        (first, last): (Option<&str>, Option<&str>),
        head: usize,
    ) -> Result<(usize, usize), Failure> {
        let (from, to) = self.current_span(start, end)?;
        let mut failed = Vec::new();
        if let Some(first) = first
            && !edge_holds(&self.buf.lines[from - 1], first)
        {
            failed.push(Anchor {
                name: "first",
                text: first,
                number: from,
                line: self.field_line("first", head),
            });
        }
        if let Some(last) = last
            && !edge_holds(&self.buf.lines[to - 1], last)
        {
            failed.push(Anchor {
                name: "last",
                text: last,
                number: to,
                line: self.field_line("last", head),
            });
        }
        let mut failed = failed.into_iter();
        let Some(head) = failed.next() else {
            return Ok((from, to));
        };
        Err(self.anchor_failure(&head, failed.next().as_ref(), (from, to)))
    }

    /// The current lines of a span. Without a version, every version since
    /// the file loaded must give the same lines.
    fn current_span(&self, start: usize, end: usize) -> Result<(usize, usize), Failure> {
        if let Some(version) = self.file.version {
            let (from, to, _) = self
                .buf
                .rebase_span(version, start, end)
                .map_err(|conflict| self.conflict(conflict))?;
            return Ok((from, to));
        }
        if let Some(span) = self.buf.version_free_span(start, end) {
            return Ok(span);
        }
        // A span outside the file is a conflict for every version.
        self.buf
            .rebase_span(self.buf.version, start, end)
            .map_err(|conflict| self.conflict(conflict))?;
        Err(self.needs_version())
    }

    fn needs_version(&self) -> Failure {
        let pad = if self.prefix.is_empty() { "  " } else { "    " };
        let diagnostic = Diagnostic::new(self.file_line, "`lines N..N` needs a version")
            .label("no version")
            .note(
                "an edit since the file loaded moved or changed these lines, \
                 so tx cannot tell which version they come from",
            )
            .help("write the version from your read of the file in place of N")
            .help_lines([format!("{pad}file {{ {}@vN }}", self.file.path)]);
        self.reject(diagnostic).marked_file(self.file)
    }

    fn anchor_failure(
        &self,
        head: &Anchor,
        other: Option<&Anchor>,
        (from, to): (usize, usize),
    ) -> Failure {
        let shown = |anchor: &Anchor| self.quote(anchor.name, anchor.text);
        let miss = |anchor: &Anchor| {
            if anchor.text.is_empty() {
                format!(
                    "{} stands for a line with no text, not for line {}",
                    shown(anchor),
                    anchor.number
                )
            } else {
                format!("{} is not in line {}", shown(anchor), anchor.number)
            }
        };
        let label = if head.text.is_empty() {
            format!("line {} has text", head.number)
        } else {
            format!("not in line {}", head.number)
        };
        let mut diagnostic =
            Diagnostic::new(head.line, format!("{} of {}", miss(head), self.tag())).label(label);
        if let Some(other) = other {
            diagnostic = diagnostic.note(miss(other));
        }
        let mut checked = vec![from];
        if to != from {
            checked.push(to);
        }
        let mut rows = Vec::new();
        for number in checked {
            rows.push(format!("{number}|{}", self.buf.lines[number - 1]));
        }
        let diagnostic = diagnostic
            .note("the checked lines read now")
            .note_lines(rows)
            .help("write text from these lines, or correct the line numbers");
        self.reject(diagnostic).marked_field(head.name, head.text)
    }

    /// `head` is the program line of the head of the target.
    fn target(&self, target: &Target, head: usize) -> Result<(usize, usize), Failure> {
        match target {
            Target::Lines {
                start,
                end,
                first,
                last,
            } => self.span((*start, *end), (first.as_deref(), last.as_deref()), head),
            Target::Line { where_text } => {
                let found = self.locate("where", where_text, self.field_line("where", head))?;
                Ok((found, found))
            }
            Target::Block { kind, where_text } => {
                let found = self.locate("where", where_text, self.field_line("where", head))?;
                select_block(&self.buf.lines, found, domain_kind(*kind))
                    .map_err(|reason| self.block_failure(*kind, (where_text, found), &reason, head))
            }
            Target::Region { from, until } => self.region((from, until), head),
        }
    }

    fn block_failure(
        &self,
        kind: BlockKind,
        (where_text, found): (&str, usize),
        reason: &str,
        line: usize,
    ) -> Failure {
        let word = format!("{kind:?}").to_lowercase();
        let diagnostic = Diagnostic::new(
            line,
            format!(
                "`block {word}` finds no block for {} in {}",
                self.quote("where", where_text),
                self.tag()
            ),
        )
        .label(reason)
        .note("the located line")
        .note_lines([format!("{found}|{}", self.buf.lines[found - 1])])
        .help("write another block kind, or `where` text on the line that opens the block");
        self.reject(diagnostic).marked("block ", word)
    }

    fn place(&self, place: &Place, head: usize) -> Result<usize, Failure> {
        match place {
            Place::Before(target) => Ok(self.target(target, head)?.0),
            Place::After(target) => Ok(self.target(target, head)?.1 + 1),
            Place::BeforeFirstLine => Ok(1),
            Place::AfterLastLine => Ok(self.buf.lines.len() + 1),
        }
    }
}

/// `tx-lang` and `tx-domain` each define `BlockKind` and neither may
/// depend on the other, so this crate converts between the two enums.
fn domain_kind(kind: BlockKind) -> DomainKind {
    match kind {
        BlockKind::Indent => DomainKind::Indent,
        BlockKind::Brace => DomainKind::Brace,
        BlockKind::Bracket => DomainKind::Bracket,
        BlockKind::Paren => DomainKind::Paren,
        BlockKind::Para => DomainKind::Para,
    }
}

/// Rows `N|text` for the numbered lines, at most `LISTED_LINES_CAP` of
/// them, then a row that counts the rest.
fn list_lines(lines: &[String], numbers: &[usize]) -> Vec<String> {
    let mut rows = Vec::new();
    for number in numbers.iter().take(LISTED_LINES_CAP) {
        rows.push(format!("{number}|{}", lines[number - 1]));
    }
    if numbers.len() > LISTED_LINES_CAP {
        rows.push(format!("... and {} more", numbers.len() - LISTED_LINES_CAP));
    }
    rows
}

/// Text without case, with each run of whitespace as one space, and with
/// no space at either end.
fn fold(text: &str) -> String {
    let mut folded = String::new();
    for word in text.split_whitespace() {
        if !folded.is_empty() {
            folded.push(' ');
        }
        folded.push_str(word);
    }
    folded.to_lowercase()
}

/// The paths that a program names, or `None` when it does not parse.
pub(crate) fn program_paths(source: &str) -> Option<Vec<String>> {
    let program = tx_lang::parse(source).ok()?;
    let mut paths = Vec::new();
    for statement in &program.statements {
        let (files, to_file) = match &statement.verb {
            Verb::Replace { files, .. }
            | Verb::Delete { files, .. }
            | Verb::Insert { files, .. }
            | Verb::Sub { files, .. }
            | Verb::Create { files, .. } => (files, None),
            Verb::Move { files, to_file, .. } => (files, Some(to_file)),
        };
        for file in files {
            paths.push(file.path.clone());
        }
        if let Some(to_file) = to_file {
            paths.push(to_file.path.clone());
        }
    }
    Some(paths)
}

/// Each file of a statement, with the program line that names it.
fn files_of<'a>(statement: &'a Statement, layout: &Layout) -> Vec<(&'a FileRef, usize)> {
    let line = statement.line;
    let (files, to_file) = match &statement.verb {
        Verb::Replace { files, .. }
        | Verb::Delete { files, .. }
        | Verb::Insert { files, .. }
        | Verb::Sub { files, .. }
        | Verb::Create { files, .. } => (files, None),
        Verb::Move { files, to_file, .. } => (files, Some(to_file)),
    };
    let mut named = Vec::new();
    for (index, file) in files.iter().enumerate() {
        named.push((file, layout.path(2, line, index)));
    }
    if let Some(to_file) = to_file {
        named.push((to_file, layout.path(4, line, 0)));
    }
    named
}

/// A statement that edits the file that a `create` of the same program
/// makes.
fn edits_new_file(line: usize, file: &FileRef) -> Failure {
    let diagnostic = Diagnostic::new(line, format!("this program creates {}", file.path))
        .help("write all lines of the new file in its `create`");
    Failure::new(3, Some(&file.path), diagnostic).marked_file(file)
}

/// A path that one statement names twice.
fn path_twice(line: usize, file: &FileRef) -> Failure {
    let diagnostic = Diagnostic::new(line, "path named twice").help("write each path once");
    Failure::new(3, Some(&file.path), diagnostic).marked_file(file)
}

/// The lines of a field as a help shows it, in the one spelling that the
/// parser accepts.
fn field_example(name: &str, value: &str) -> Vec<String> {
    tx_lang::field_lines(name, &[value])
}

/// True when a line passes the check of a `first` or a `last` text. An
/// empty text stands for a line with no text: an empty line, or a line
/// of white space.
fn edge_holds(line: &str, text: &str) -> bool {
    if text.is_empty() {
        line.trim().is_empty()
    } else {
        line.contains(text)
    }
}

/// The text of the op for a gap, or `None` when another op carries it. On an
/// empty file one op fills the file, because two ops at one place would
/// need a version that the plan cannot know.
fn gap_text(gap: &GapEdit, gaps: &[GapEdit]) -> Option<String> {
    let mut lines = gap.lines.clone();
    for other in gaps {
        let same_place = other.origin.rel == gap.origin.rel && other.at == gap.at;
        if !same_place || other.empty_tail == gap.empty_tail {
            continue;
        }
        if gap.empty_tail {
            return None;
        }
        lines.extend(other.lines.iter().cloned());
    }
    Some(join_lines(&lines))
}

fn join_lines(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// The later statement of two, then the earlier one.
fn order<'a>(one: &'a Origin, other: &'a Origin) -> (&'a Origin, &'a Origin) {
    if one.statement >= other.statement {
        (one, other)
    } else {
        (other, one)
    }
}

/// Two statements that collide. The diagnostic marks the header of the
/// later statement and names the earlier one.
fn collision(later: &Origin, earlier: &Origin, headline: String, help: &str) -> Failure {
    let diagnostic = Diagnostic::new(later.statement, headline)
        .label("this statement")
        .note(format!(
            "the other statement is the {} at program line {}",
            earlier.verb, earlier.statement
        ))
        .help(help);
    Failure::new(2, Some(&later.path), diagnostic)
}

fn check_overlaps(plan: &mut Plan) -> Result<(), Failure> {
    plan.ranges.sort_by(|left, right| {
        (&left.origin.rel, left.start).cmp(&(&right.origin.rel, right.start))
    });
    plan.gaps.sort_by(|left, right| {
        (&left.origin.rel, left.at, left.empty_tail).cmp(&(
            &right.origin.rel,
            right.at,
            right.empty_tail,
        ))
    });
    for pair in plan.ranges.windows(2) {
        let [first, second] = pair else { continue };
        if first.origin.rel == second.origin.rel && second.start <= first.end {
            let (later, earlier) = order(&first.origin, &second.origin);
            let headline = format!(
                "{} and {} change the same line, {}:{}",
                later.verb, earlier.verb, second.origin.path, second.start
            );
            let help = "write one statement for that line, or change the target of one statement";
            return Err(collision(later, earlier, headline, help));
        }
    }
    for pair in plan.gaps.windows(2) {
        let [first, second] = pair else { continue };
        if first.origin.rel == second.origin.rel
            && first.at == second.at
            && first.empty_tail == second.empty_tail
        {
            let (later, earlier) = order(&first.origin, &second.origin);
            let headline = format!(
                "{} and {} add lines at the same place, {} before line {}",
                later.verb, earlier.verb, first.origin.path, first.at
            );
            let help = "write one statement for that place, or change the place of one statement";
            return Err(collision(later, earlier, headline, help));
        }
    }
    for gap in &plan.gaps {
        let below = plan
            .ranges
            .partition_point(|range| (&range.origin.rel, range.start) < (&gap.origin.rel, gap.at));
        let Some(index) = below.checked_sub(1) else {
            continue;
        };
        let range = &plan.ranges[index];
        if range.origin.rel == gap.origin.rel && gap.at <= range.end {
            return Err(gap_inside(gap, range));
        }
    }
    Ok(())
}

fn gap_inside(gap: &GapEdit, range: &RangeEdit) -> Failure {
    let path = &gap.origin.path;
    let (start, end, at) = (range.start, range.end, gap.at);
    if gap.origin.statement == range.origin.statement {
        let diagnostic = Diagnostic::new(
            gap.origin.statement,
            format!(
                "{} destination in {path} before line {at} is inside its own source lines {start}..{end}",
                gap.origin.verb
            ),
        )
        .label("this statement")
        .help("write a destination outside the lines that the statement moves");
        return Failure::new(2, Some(path), diagnostic);
    }
    let (later, earlier) = order(&gap.origin, &range.origin);
    let headline = format!(
        "the place of {} before line {at} of {path} is inside lines {start}..{end} of {}",
        gap.origin.verb, range.origin.verb
    );
    let help = "write one statement for these lines, or change the place or the target";
    collision(later, earlier, headline, help)
}

struct SubJob<'a> {
    /// Program line of the statement.
    statement: usize,
    layout: &'a Layout,
    files: &'a [FileRef],
    scope: &'a Scope,
    find: &'a str,
    with: &'a str,
    expect: usize,
}

impl SubJob<'_> {
    fn scope_line(&self) -> usize {
        self.layout.field("target", 2, self.statement)
    }

    fn find_line(&self) -> usize {
        self.layout.value("find", 2, self.statement)
    }

    fn with_line(&self) -> usize {
        self.layout.value("with", 2, self.statement)
    }

    fn expect_line(&self) -> usize {
        self.layout.value("expect", 2, self.statement)
    }
}

/// The matches of one file in a `sub`, for the count check and its hint.
struct FileCount<'a> {
    tag: String,
    path: &'a str,
    /// The program line of the path.
    line: usize,
    lines: &'a [String],
    count: usize,
    /// Numbers of the lines that have a match.
    matched: Vec<usize>,
    /// Occurrences of the pattern text, read as literal text.
    literal: usize,
    /// First line of a `target { line }` with no `where`, where the
    /// replacement drops the indent of the line.
    dedented: Option<usize>,
}

impl<S: FileStore> Workspace<S> {
    /// Stage a program as one transaction, or stage nothing.
    pub(crate) fn exec(
        &mut self,
        source: &str,
        actor: &str,
        intent: &str,
        full_diff: bool,
    ) -> (Response, Vec<Event>) {
        let parsed = match tx_lang::parse_mapped(source) {
            Ok(parsed) => parsed,
            Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
        };
        match self.plan_program(&parsed.program, actor) {
            Ok(plan) => {
                let ops = self.build_ops(&plan);
                let staged = match self.stage_tx(&ops, actor, intent, source) {
                    Ok(staged) => staged,
                    Err(failure) => return failure,
                };
                let mut report = String::new();
                for note in &parsed.notes {
                    let _ = writeln!(report, "note: {note}");
                }
                report.push_str(&self.render_report(&parsed.program, &plan, &staged, full_diff));
                self.finish_tx(staged, report)
            }
            Err(failures) => self.reject_program(source, actor, failures, &parsed),
        }
    }

    /// The reply for the failed statements. The code and the path come
    /// from the first failure. The event log keeps the first line of the
    /// reply. A repair can change the line count, so each line goes
    /// through the map to the program as sent, and the notes of the
    /// repairs show what tx changed.
    fn reject_program(
        &mut self,
        source: &str,
        actor: &str,
        failures: Vec<Failure>,
        parsed: &tx_lang::Parsed,
    ) -> (Response, Vec<Event>) {
        let code = failures.first().map_or(2, |failure| failure.code);
        let path = failures.first().and_then(|failure| failure.path.clone());
        let mut diagnostics = Vec::new();
        for mut failure in failures {
            failure.diagnostic.line = parsed.sent_line(failure.diagnostic.line);
            diagnostics.push(failure.resolve(source));
        }
        let mut closing = Vec::new();
        for note in &parsed.notes {
            closing.push(format!("note: {note}"));
        }
        let text = format!("{}\n", render_with_notes(&diagnostics, &closing));
        let events = if code == 2 {
            self.record_rejected_edit(actor, &text, path)
        } else {
            vec![]
        };
        (Response::err(code, text), events)
    }

    /// Load the files of each statement. A statement with a file that
    /// does not load has its failure here, and `tx` resolves it no further.
    fn load_program_files(&mut self, program: &Program) -> Vec<Option<Failure>> {
        let mut loaded = BTreeSet::new();
        let mut failures = Vec::new();
        for statement in &program.statements {
            failures.push(self.load_statement_files(statement, &mut loaded));
        }
        failures
    }

    fn load_statement_files(
        &mut self,
        statement: &Statement,
        loaded: &mut BTreeSet<PathBuf>,
    ) -> Option<Failure> {
        let layout = Layout::new(statement);
        let creates = matches!(statement.verb, Verb::Create { .. });
        for (file, line) in files_of(statement, &layout) {
            let rel = match self.store.resolve_rel_path(&file.path) {
                Ok(rel) => rel,
                Err(err) => return Some(path_failure(line, file, &err)),
            };
            if let Some(refusal) = state_dir_refusal(&rel, &file.path) {
                let diagnostic = Diagnostic::new(line, refusal);
                return Some(Failure::new(2, None, diagnostic).marked_path(&file.path));
            }
            if creates {
                return self.open_new_file(rel, file, line, loaded);
            }
            if loaded.contains(&rel) {
                let made_here = self
                    .buffers
                    .get(&rel)
                    .is_some_and(|buf| buf.is_new() && !buf.is_dirty());
                if made_here {
                    return Some(edits_new_file(line, file));
                }
                continue;
            }
            let Err((code, message)) = self.ensure_loaded(&rel) else {
                loaded.insert(rel);
                continue;
            };
            let failure = if code == 4 {
                text_failure(line, (code, message, None)).marked_file(file)
            } else if self.store.exists(&rel) {
                unloadable_file(line, file, &message)
            } else {
                missing_file(line, file)
            };
            return Some(failure);
        }
        None
    }

    /// Give a `create` an empty buffer for its file. The file must exist
    /// neither on disk nor in a staged `create`, and no other statement of
    /// the program may name it before.
    fn open_new_file(
        &mut self,
        rel: PathBuf,
        file: &FileRef,
        line: usize,
        loaded: &mut BTreeSet<PathBuf>,
    ) -> Option<Failure> {
        let staged = self.buffers.get(&rel).is_some_and(Buffer::is_dirty);
        if loaded.contains(&rel) || staged || self.store.exists(&rel) {
            let diagnostic = Diagnostic::new(line, format!("{} exists", file.path))
                .help("write a path that no file has, or edit the file with another verb");
            return Some(Failure::new(2, Some(&file.path), diagnostic).marked_file(file));
        }
        if !self.buffers.get(&rel).is_some_and(Buffer::is_new) {
            self.buffers
                .insert(rel.clone(), Buffer::new_file(rel.clone()));
        }
        loaded.insert(rel);
        None
    }

    /// Resolve every statement. Each failed statement gives one failure,
    /// and the overlap check runs only when none failed.
    fn plan_program(&mut self, program: &Program, actor: &str) -> Result<Plan, Vec<Failure>> {
        let load_failures = self.load_program_files(program);
        let mut plan = Plan::default();
        let mut failures = Vec::new();
        for (statement, load_failure) in program.statements.iter().zip(load_failures) {
            if let Some(failure) = load_failure {
                failures.push(failure);
                continue;
            }
            match self.plan_statement(statement, actor) {
                Ok(planned) => {
                    plan.ranges.extend(planned.ranges);
                    plan.gaps.extend(planned.gaps);
                    plan.picks.extend(planned.picks);
                }
                Err(failure) => failures.push(failure),
            }
        }
        if !failures.is_empty() {
            return Err(failures);
        }
        check_overlaps(&mut plan).map_err(|failure| vec![failure])?;
        Ok(plan)
    }

    fn site<'a>(
        &'a self,
        layout: &'a Layout,
        statement: usize,
        (file, file_line): (&'a FileRef, usize),
        prefix: &'static str,
    ) -> Result<Site<'a>, Failure> {
        let rel = self
            .store
            .resolve_rel_path(&file.path)
            .map_err(|err| path_failure(file_line, file, &err))?;
        let Some(buf) = self.buffers.get(&rel) else {
            return Err(unloadable_file(file_line, file, "the file is not loaded"));
        };
        Ok(Site {
            statement,
            file,
            file_line,
            prefix,
            layout,
            rel,
            buf,
        })
    }

    /// The site of each file of a statement. A path may occur only once.
    fn sites<'a>(
        &'a self,
        layout: &'a Layout,
        statement: usize,
        files: &'a [FileRef],
    ) -> Result<Vec<Site<'a>>, Failure> {
        let mut seen = BTreeSet::new();
        let mut sites = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let at = layout.path(2, statement, index);
            let site = self.site(layout, statement, (file, at), "")?;
            if !seen.insert(site.rel.clone()) {
                return Err(path_twice(at, file));
            }
            sites.push(site);
        }
        Ok(sites)
    }

    fn plan_statement(&self, statement: &Statement, actor: &str) -> Result<Plan, Failure> {
        let line = statement.line;
        let layout = Layout::new(statement);
        let mut plan = Plan::default();
        match &statement.verb {
            Verb::Replace {
                files,
                target,
                with,
            } => {
                let head = layout.field("target", 2, line);
                for site in self.sites(&layout, line, files)? {
                    let span = site.target(target, head)?;
                    self.check_read(&site, target, span, actor)?;
                    let mut edit = site.range_edit("replace", span, with.clone());
                    site.align_edit(&mut edit)?;
                    plan.ranges.push(edit);
                }
            }
            Verb::Delete { files, target } => {
                let head = layout.field("target", 2, line);
                for site in self.sites(&layout, line, files)? {
                    let span = site.target(target, head)?;
                    self.check_read(&site, target, span, actor)?;
                    plan.ranges
                        .push(site.range_edit("delete", span, Vec::new()));
                }
            }
            Verb::Insert { .. } => self.plan_insert(statement, &layout, actor, &mut plan)?,
            Verb::Create { files, with } => {
                for site in self.sites(&layout, line, files)? {
                    let at = (&Place::BeforeFirstLine, 1);
                    plan.gaps.push(site.gap_edit("create", at, with.clone()));
                }
            }
            Verb::Move { .. } => self.plan_move(statement, &layout, actor, &mut plan)?,
            Verb::Sub {
                files,
                scope,
                find,
                with,
                expect,
            } => {
                let job = SubJob {
                    statement: line,
                    layout: &layout,
                    files,
                    scope,
                    find,
                    with,
                    expect: *expect,
                };
                plan.ranges = self.plan_sub(&job, actor)?;
            }
        }
        for note in layout.picks.take() {
            plan.picks.push((line, note));
        }
        Ok(plan)
    }

    fn plan_insert(
        &self,
        statement: &Statement,
        layout: &Layout,
        actor: &str,
        plan: &mut Plan,
    ) -> Result<(), Failure> {
        let Verb::Insert {
            files,
            place,
            with,
            as_written,
        } = &statement.verb
        else {
            unreachable!("plan_statement passes only an insert");
        };
        let head = layout.field("place", 2, statement.line);
        for site in self.sites(layout, statement.line, files)? {
            let at = site.place(place, head)?;
            self.check_place(&site, place, head, actor)?;
            let mut edit = site.gap_edit("insert", (place, at), with.clone());
            site.align_insert(place, head, *as_written, &mut edit)?;
            plan.gaps.push(edit);
        }
        Ok(())
    }

    /// A `move` has exactly one source file: the parser rejects several.
    fn plan_move(
        &self,
        statement: &Statement,
        layout: &Layout,
        actor: &str,
        plan: &mut Plan,
    ) -> Result<(), Failure> {
        let Verb::Move {
            files,
            target,
            to_file,
            to_place,
        } = &statement.verb
        else {
            return Ok(());
        };
        let line = statement.line;
        let from = self.site(layout, line, (&files[0], layout.path(2, line, 0)), "")?;
        let to_at = layout.path(4, line, 0);
        let to = self.site(layout, line, (to_file, to_at), "to ")?;
        let (start, end) = from.target(target, layout.field("target", 2, line))?;
        self.check_read(&from, target, (start, end), actor)?;
        let place_head = layout.field("place", 4, line);
        let at = to.place(to_place, place_head)?;
        self.check_place(&to, to_place, place_head, actor)?;
        let moved = from.buf.lines[start - 1..end].to_vec();
        plan.ranges
            .push(from.range_edit("move", (start, end), Vec::new()));
        plan.gaps.push(to.gap_edit("move", (to_place, at), moved));
        Ok(())
    }

    /// Check a text target from the version that the statement was written
    /// from: the version in `file`, else the version that the actor last
    /// read. Text written from an older view would otherwise delete the
    /// lines that another actor changed since then. A `lines N..N` span
    /// rebases from its own version instead.
    fn check_read(
        &self,
        site: &Site<'_>,
        target: &Target,
        span: (usize, usize),
        actor: &str,
    ) -> Result<(), Failure> {
        if matches!(target, Target::Lines { .. }) {
            return Ok(());
        }
        self.check_since(
            site,
            span,
            actor,
            matches!(target, Target::Block { .. } | Target::Region { .. }),
        )
    }

    /// `from_text` is true for a block or region: tx found its range in the
    /// current text, so a deletion right below it may have cut its last lines.
    fn check_since(
        &self,
        site: &Site<'_>,
        (start, end): (usize, usize),
        actor: &str,
        from_text: bool,
    ) -> Result<(), Failure> {
        let read = self.last_read(actor, &site.rel);
        let (seen, since) = match (site.file.version, read) {
            (Some(version), _) => (version, format!("v{version}, the version in `file`")),
            (None, Some(read)) => (read, format!("your last read at v{read}")),
            (None, None) => {
                let loaded = site.buf.base_version;
                (loaded, format!("the file loaded at v{loaded}"))
            }
        };
        site.buf
            .check_reached(seen, start, end)
            .map_err(|conflict| site.conflict(conflict))?;
        let checked = if from_text {
            site.buf.check_block_others_since(seen, start, end, actor)
        } else {
            site.buf.check_others_since(seen, start, end, actor)
        };
        checked.map_err(|mut conflict| {
            conflict.reason = format!(
                "{} since {since}; read the lines again before you write them",
                conflict.reason
            );
            site.conflict(conflict)
        })
    }

    /// `insert`, `sub`, and the destination of `move` have no read check
    /// of their own. A version in `file` asks for the check of
    /// `check_read` on the lines that the statement locates. `None` is an
    /// edge of the file: it locates no lines, so tx checks only that the
    /// version exists.
    fn check_version(
        &self,
        site: &Site<'_>,
        span: Option<(usize, usize)>,
        actor: &str,
    ) -> Result<(), Failure> {
        let Some(version) = site.file.version else {
            return Ok(());
        };
        match span {
            Some(span) => self.check_since(site, span, actor, false),
            None => site
                .buf
                .check_reached(version, 1, 1)
                .map_err(|conflict| site.conflict(conflict)),
        }
    }

    /// The version check of a `place`. A `lines N..N` span rebases from
    /// its own version.
    fn check_place(
        &self,
        site: &Site<'_>,
        place: &Place,
        head: usize,
        actor: &str,
    ) -> Result<(), Failure> {
        if site.file.version.is_none() {
            return Ok(());
        }
        match place.target() {
            Some(Target::Lines { .. }) => Ok(()),
            Some(target) => {
                let span = site.target(target, head)?;
                self.check_version(site, Some(span), actor)
            }
            None => self.check_version(site, None, actor),
        }
    }

    fn plan_sub(&self, job: &SubJob<'_>, actor: &str) -> Result<Vec<RangeEdit>, Failure> {
        let regex = Regex::new(job.find).map_err(|err| invalid_pattern(job, &err))?;
        let template = read_replacement(&regex, job.with)
            .map_err(|reference| undefined_group(job, &reference))?;
        for note in template.notes {
            job.layout.pick(note);
        }
        let mut edits = Vec::new();
        let mut counts = Vec::new();
        for site in self.sites(job.layout, job.statement, job.files)? {
            let (from, to) = match job.scope {
                Scope::AllLines | Scope::MatchingLine => (1, site.buf.lines.len()),
                Scope::Target(target) => site.target(target, job.scope_line())?,
            };
            if !matches!(job.scope, Scope::Target(Target::Lines { .. })) {
                self.check_version(&site, (from <= to).then_some((from, to)), actor)?;
            }
            counts.push(scan_site(
                &site,
                &regex,
                (job, &template.text),
                (from, to),
                &mut edits,
            ));
        }
        check_sub_counts(job, &counts, &edits)?;
        Ok(edits)
    }

    fn build_ops(&self, plan: &Plan) -> Vec<EditOp> {
        let mut ops = Vec::new();
        for gap in plan.gaps.iter().rev() {
            if let Some(op) = self.gap_op(gap, &plan.gaps) {
                ops.push(op);
            }
        }
        for range in plan.ranges.iter().rev() {
            if !range.claim_only {
                ops.push(self.range_op(range));
            }
        }
        ops
    }

    fn gap_op(&self, gap: &GapEdit, gaps: &[GapEdit]) -> Option<EditOp> {
        let text = gap_text(gap, gaps)?;
        let buf = &self.buffers[&gap.origin.rel];
        let line_count = buf.lines.len();
        // A gap past the last line has no line to sit before. The empty
        // file is the one case where anchor line 1 does not exist.
        let (anchor, after) = if gap.at <= line_count || line_count == 0 {
            (gap.at, false)
        } else {
            (line_count, true)
        };
        Some(EditOp::Insert {
            rel: gap.origin.rel.clone(),
            version: buf.version,
            anchor,
            after,
            text,
        })
    }

    fn range_op(&self, range: &RangeEdit) -> EditOp {
        EditOp::Splice {
            rel: range.origin.rel.clone(),
            version: self.buffers[&range.origin.rel].version,
            start: range.start,
            end: range.end,
            lines: range.lines.clone(),
        }
    }
}

/// Substitute in the lines `from..=to` of one file.
fn scan_site<'a>(
    site: &Site<'a>,
    regex: &Regex,
    (job, template): (&SubJob<'_>, &str),
    (from, to): (usize, usize),
    edits: &mut Vec<RangeEdit>,
) -> FileCount<'a> {
    let mut changed: Vec<SubRun> = Vec::new();
    let mut claimed: Vec<SubRun> = Vec::new();
    let mut found = FileCount {
        tag: site.tag(),
        path: &site.file.path,
        line: site.file_line,
        lines: &site.buf.lines,
        count: 0,
        matched: Vec::new(),
        literal: 0,
        dedented: None,
    };
    for number in from..=to {
        let text = &site.buf.lines[number - 1];
        found.literal += text.matches(job.find).count();
        let hits = regex.find_iter(text).count();
        if hits == 0 {
            continue;
        }
        found.count += hits;
        found.matched.push(number);
        let replaced = regex.replace_all(text, template);
        let dropped = text.starts_with([' ', '\t']) && !replaced.starts_with([' ', '\t']);
        if dropped && found.dedented.is_none() && matches!(job.scope, Scope::MatchingLine) {
            found.dedented = Some(number);
        }
        if replaced == text.as_str() {
            push_changed_line(&mut claimed, number, text.clone());
        } else {
            push_changed_line(&mut changed, number, replaced.into_owned());
        }
    }
    for (runs, claim_only) in [(changed, false), (claimed, true)] {
        for run in runs {
            let last = run.last_line();
            let mut edit = site.range_edit("sub", (run.start, last), run.new_lines);
            edit.claim_only = claim_only;
            edits.push(edit);
        }
    }
    found
}

/// The files of a count, with their counts when there are several files.
fn found_in(counts: &[FileCount<'_>]) -> String {
    join_paths(counts, counts.len() > 1)
}

/// The paths of the files of a count, with no counts.
fn paths_of(counts: &[FileCount<'_>]) -> String {
    join_paths(counts, false)
}

fn join_paths(counts: &[FileCount<'_>], with_counts: bool) -> String {
    let mut out = String::new();
    for (index, found) in counts.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(found.path);
        if with_counts {
            let _ = write!(out, " ({})", found.count);
        }
    }
    out
}

/// Rows with a match under one `PATH@vN` header for each file. The cap
/// is for all files together.
fn list_matches(counts: &[FileCount<'_>]) -> Vec<String> {
    let mut rows = Vec::new();
    let mut shown = 0;
    let mut total = 0;
    for found in counts {
        total += found.matched.len();
        if found.matched.is_empty() || shown == LISTED_LINES_CAP {
            continue;
        }
        rows.push(found.tag.clone());
        for number in &found.matched {
            if shown == LISTED_LINES_CAP {
                break;
            }
            rows.push(format!("{number}|{}", found.lines[number - 1]));
            shown += 1;
        }
    }
    if total > LISTED_LINES_CAP {
        rows.push(format!("... and {} more", total - LISTED_LINES_CAP));
    }
    rows
}

/// A replacement that uses a group the pattern does not define.
fn undefined_group(job: &SubJob<'_>, reference: &str) -> Failure {
    let diagnostic = Diagnostic::new(
        job.with_line(),
        "the replacement uses a group that the pattern does not define",
    )
    .label(format!("no group `{reference}`"))
    .help("define the group in the pattern, or write `$$` for a literal dollar sign");
    Failure::new(3, None, diagnostic).marked_field("with", job.with)
}

fn invalid_pattern(job: &SubJob<'_>, err: &regex::Error) -> Failure {
    let text = err.to_string();
    let last = text.lines().next_back().unwrap_or("");
    let reason = last.strip_prefix("error: ").unwrap_or(last);
    let mut diagnostic = Diagnostic::new(
        job.find_line(),
        "the pattern is not a valid regular expression",
    )
    .label(reason);
    let escaped = regex::escape(job.find);
    if escaped != job.find {
        diagnostic = diagnostic
            .help("for literal text write")
            .help_lines(field_example("find", &escaped));
    }
    Failure::new(3, None, diagnostic).marked_field("find", job.find)
}

/// The pattern has no match in any file.
fn zero_match_failure(job: &SubJob<'_>, counts: &[FileCount<'_>], path: &str) -> Failure {
    let mut literal = 0;
    for found in counts {
        literal += found.literal;
    }
    let escaped = regex::escape(job.find);
    let head = Diagnostic::new(
        job.find_line(),
        format!("the pattern has no match in {}", paths_of(counts)),
    );
    let diagnostic = if literal == 0 || escaped == job.find {
        head.label("matches nothing")
            .note("`find` is a regular expression and is case-sensitive")
    } else {
        let times = if literal == 1 {
            "1 time".to_string()
        } else {
            format!("{literal} times")
        };
        head.label("matches nothing as a regular expression")
            .note(format!("the same characters occur {times} as literal text"))
            .help("for literal text write these two fields")
            .help_lines(
                field_example("find", &escaped)
                    .into_iter()
                    .chain([format!("  expect {{ {literal} }}")]),
            )
    };
    Failure::new(2, Some(path), diagnostic).marked_field("find", job.find)
}

/// The pattern has a count of matches that `expect` does not name.
fn mismatch_failure(
    job: &SubJob<'_>,
    counts: &[FileCount<'_>],
    total: usize,
    path: &str,
) -> Failure {
    let noun = if total == 1 { "match" } else { "matches" };
    let label = if counts.len() > 1 {
        format!("found {total}: {}", found_in(counts))
    } else {
        format!("found {total} in {}", found_in(counts))
    };
    let wanted = if total == 1 {
        "the match is".to_string()
    } else {
        format!("all {total} are")
    };
    let diagnostic = Diagnostic::new(
        job.expect_line(),
        format!("the pattern has {total} {noun}, not {}", job.expect),
    )
    .label(label)
    .note("the lines with a match")
    .note_lines(list_matches(counts))
    .help(format!(
        "write this if {wanted} intended, or narrow the scope or the pattern"
    ))
    .help_lines([format!("  expect {{ {total} }}")]);
    Failure::new(2, Some(path), diagnostic).marked_field("expect", job.expect.to_string())
}

/// `target { line }` with no `where`: `find` takes the indent of the line
/// and `with` gives none back. The writer may have left the indent out of `with`.
fn dedent_failure(job: &SubJob<'_>, found: &FileCount<'_>, number: usize) -> Failure {
    let diagnostic = Diagnostic::new(
        job.with_line(),
        format!("sub drops the indent of line {number} of {}", found.path),
    )
    .label("the new text starts with no indent")
    .note("the line now")
    .note_lines([format!("{number}|{}", found.lines[number - 1])])
    .help("start `with` with the same indent, or start `find` after the indent, or add a `where` if you mean to drop it");
    Failure::new(2, Some(found.path), diagnostic).marked_field("with", job.with)
}

/// `target { line }` with no `where`, and `find` matches several lines of a file.
fn several_lines_failure(
    job: &SubJob<'_>,
    counts: &[FileCount<'_>],
    found: &FileCount<'_>,
) -> Failure {
    let diagnostic = Diagnostic::new(
        job.find_line(),
        format!(
            "`target {{ line }}` has no `where`, and `find` matches {} lines of {}",
            found.matched.len(),
            found.path
        ),
    )
    .label("must match exactly 1 line")
    .note("the lines with a match")
    .note_lines(list_matches(counts))
    .help("write `where` with text of the one line, or a `find` that matches one line");
    Failure::new(2, Some(found.path), diagnostic).marked_field("find", job.find)
}

/// The pattern has no match in one file of several.
fn absent_failure(counts: &[FileCount<'_>], absent: &FileCount<'_>) -> Failure {
    let mut present = String::new();
    for found in counts {
        if found.count == 0 {
            continue;
        }
        if !present.is_empty() {
            present.push_str(", ");
        }
        let _ = write!(present, "{} ({})", found.path, found.count);
    }
    let diagnostic = Diagnostic::new(
        absent.line,
        format!("the pattern has no match in {}", absent.path),
    )
    .label("no match in this file")
    .note(format!("the pattern has matches in {present}"))
    .help("remove this path from the `file` field, or change the pattern");
    Failure::new(2, Some(absent.path), diagnostic).marked_path(absent.path)
}

fn unchanged_failure(job: &SubJob<'_>, counts: &[FileCount<'_>], path: &str) -> Failure {
    let diagnostic = Diagnostic::new(
        job.find_line(),
        format!("sub changes nothing in {}", paths_of(counts)),
    )
    .label("every match is replaced by the same text")
    .note("`find` and `with` give the same text")
    .help("write a `with` text that differs from the match, or remove this statement");
    Failure::new(2, Some(path), diagnostic).marked_field("find", job.find)
}

fn check_sub_counts(
    job: &SubJob<'_>,
    counts: &[FileCount<'_>],
    edits: &[RangeEdit],
) -> Result<(), Failure> {
    let mut total = 0;
    for found in counts {
        total += found.count;
    }
    let first_path = counts.first().map_or("", |found| found.path);
    if total == 0 {
        return Err(zero_match_failure(job, counts, first_path));
    }
    if matches!(job.scope, Scope::MatchingLine) {
        for found in counts {
            if found.matched.len() > 1 {
                return Err(several_lines_failure(job, counts, found));
            }
        }
    }
    if total != job.expect {
        return Err(mismatch_failure(job, counts, total, first_path));
    }
    for found in counts {
        if let Some(number) = found.dedented {
            return Err(dedent_failure(job, found, number));
        }
    }
    if counts.len() > 1 {
        for found in counts {
            if found.count == 0 {
                return Err(absent_failure(counts, found));
            }
        }
    }
    let mut changed = false;
    for edit in edits {
        changed |= !edit.claim_only;
    }
    if !changed {
        return Err(unchanged_failure(job, counts, first_path));
    }
    Ok(())
}

/// Final first line of an edit, after every other edit of the program.
/// A gap at the first line of a range lies above that range, and a range
/// that starts at a gap lies below it.
fn final_start(plan: &Plan, rel: &Path, line: usize, is_gap: bool) -> usize {
    let mut added = 0;
    let mut removed = 0;
    for range in &plan.ranges {
        if range.origin.rel == rel && range.start < line {
            added += range.lines.len();
            removed += range.end - range.start + 1;
        }
    }
    for gap in &plan.gaps {
        let above = gap.at < line || (!is_gap && gap.at == line);
        if gap.origin.rel == rel && above {
            added += gap.lines.len();
        }
    }
    line + added - removed
}

/// Lines that one op writes above a gap in an empty file. The insert after
/// the last line goes below the insert before the first line.
fn lines_merged_above(plan: &Plan, gap: &GapEdit) -> usize {
    let mut above = 0;
    for other in &plan.gaps {
        let same_place = other.origin.rel == gap.origin.rel && other.at == gap.at;
        if gap.empty_tail && same_place && !other.empty_tail {
            above += other.lines.len();
        }
    }
    above
}

fn span_label(start: usize, length: usize) -> String {
    format!("{start}..{}", start + length - 1)
}

fn substitutions_label(count: usize) -> String {
    if count == 1 {
        "1 substitution".to_string()
    } else {
        format!("{count} substitutions")
    }
}

impl<S: FileStore> Workspace<S> {
    /// One `OK` line for each statement, in program order. Coordinates
    /// and versions describe the buffers after the whole program.
    fn render_report(
        &self,
        program: &Program,
        plan: &Plan,
        staged: &StagedTx,
        full_diff: bool,
    ) -> String {
        let mut out = String::new();
        for statement in &program.statements {
            let mut reports = self.statement_report(statement, plan);
            if let Some((header, _)) = reports.first_mut() {
                for (at, note) in &plan.picks {
                    if *at == statement.line {
                        let _ = write!(header, "\nnote: {note}");
                    }
                }
            }
            for (header, view) in reports {
                let tx_id = staged.tx_id;
                let _ = writeln!(out, "OK tx#{tx_id} line {}: {header}", statement.line);
                if !full_diff {
                    out.push_str(&view);
                }
            }
        }
        if full_diff {
            out.push_str(&staged.diff);
        }
        out
    }

    fn tag(&self, origin: &Origin) -> String {
        format!("{}@v{}", origin.path, self.buffers[&origin.rel].version)
    }

    /// The report lines of a statement: one for each file it edits.
    fn statement_report(&self, statement: &Statement, plan: &Plan) -> Vec<(String, String)> {
        let line = statement.line;
        let mut ranges = plan
            .ranges
            .iter()
            .filter(|edit| edit.origin.statement == line);
        let mut gaps = plan
            .gaps
            .iter()
            .filter(|edit| edit.origin.statement == line);
        match &statement.verb {
            Verb::Sub {
                files,
                scope,
                expect,
                ..
            } => {
                vec![(self.sub_report(files, scope, *expect), String::new())]
            }
            Verb::Replace { .. } | Verb::Delete { .. } => {
                ranges.map(|range| self.range_report(plan, range)).collect()
            }
            Verb::Insert { .. } | Verb::Create { .. } => {
                gaps.map(|gap| self.gap_report(plan, gap, None)).collect()
            }
            Verb::Move { .. } => {
                let (Some(gap), Some(range)) = (gaps.next(), ranges.next()) else {
                    return Vec::new();
                };
                vec![self.gap_report(plan, gap, Some(range))]
            }
        }
    }

    fn range_report(&self, plan: &Plan, range: &RangeEdit) -> (String, String) {
        let start = final_start(plan, &range.origin.rel, range.start, false);
        let new_len = range.lines.len();
        let old_len = range.end - range.start + 1;
        let tag = self.tag(&range.origin);
        let view = self.buffers[&range.origin.rel].boundary_view(start, new_len);
        if new_len == 0 {
            return (format!("delete {tag} at {start} (-{old_len})"), view);
        }
        let label = span_label(start, new_len);
        let mut header = format!("replace {tag} {label} (+{new_len} -{old_len})");
        if let Some(note) = &range.note {
            let _ = write!(header, "\nnote: {note}");
        }
        (header, view)
    }

    /// Report an insert, or a move when `source` holds its source range.
    fn gap_report(
        &self,
        plan: &Plan,
        gap: &GapEdit,
        source: Option<&RangeEdit>,
    ) -> (String, String) {
        let start =
            final_start(plan, &gap.origin.rel, gap.at, true) + lines_merged_above(plan, gap);
        let length = gap.lines.len();
        let tag = self.tag(&gap.origin);
        let label = span_label(start, length);
        let view = self.buffers[&gap.origin.rel].boundary_view(start, length);
        let Some(from) = source else {
            let mut header = format!("{} {tag} {label} (+{length})", gap.origin.verb);
            if let Some(note) = &gap.note {
                let _ = write!(header, "\nnote: {note}");
            }
            return (header, view);
        };
        let from_tag = self.tag(&from.origin);
        (
            format!("move {length} lines {from_tag} -> {tag} {label}"),
            view,
        )
    }

    fn sub_report(&self, files: &[FileRef], scope: &Scope, count: usize) -> String {
        let mut report = format!("sub {} in", substitutions_label(count));
        for file in files {
            let Ok(rel) = self.store.resolve_rel_path(&file.path) else {
                continue;
            };
            let _ = write!(report, " {}@v{}", file.path, self.buffers[&rel].version);
        }
        if matches!(scope, Scope::MatchingLine) {
            report.push_str("\nnote: no `where`: tx took the one line that `find` matches");
        }
        report
    }
}

#[cfg(test)]
#[path = "exec_tests.rs"]
mod tests;
