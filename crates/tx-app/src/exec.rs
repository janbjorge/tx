//! Run a `tx exec` program as one atomic batch.
//!
//! Every statement resolves against the buffers as they stand before the
//! program. The batch applies ops one after another, and each later op
//! rebases over the earlier ops of the same batch. Inserts run first and
//! each range edit follows, from the bottom of a file to the top. All ops
//! carry the pre-program version, so the rebase keeps the coordinates of
//! the plan valid. An insert at the edge of a range shifts that range and
//! never conflicts with it. Ops further down the file never move ops
//! further up. A move splits into a delete and an insert for this reason.

use crate::edit::{OpErr, StagedBatch, format_conflict};
use crate::store::FileStore;
use crate::workspace::Workspace;
use regex::Regex;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tx_domain::block::{BlockKind as DomainKind, select_block};
use tx_domain::buffer::{Buffer, ConflictError};
use tx_domain::protocol::{EditOp, Event, Response};
use tx_lang::{BlockKind, FileRef, Place, Program, Scope, Statement, Target, Verb};

/// Longest list of line numbers that an error prints.
const LISTED_LINES_CAP: usize = 10;

/// Most lines that a `where|` near match lists.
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
}

/// The gap before line `at` that an edit fills. `at` is one past the
/// last line for the end of the file.
struct GapEdit {
    origin: Origin,
    at: usize,
    lines: Vec<String>,
}

#[derive(Default)]
struct Plan {
    ranges: Vec<RangeEdit>,
    gaps: Vec<GapEdit>,
}

/// One file of one statement, with the buffer before the program.
/// `file_line` is the program line that names the file. `prefix` is `to `
/// for the destination of a `move`.
struct Site<'a> {
    statement: usize,
    file: &'a FileRef,
    file_line: usize,
    prefix: &'static str,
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
        }
    }

    fn gap_edit(&self, verb: &'static str, at: usize, lines: Vec<String>) -> GapEdit {
        GapEdit {
            origin: self.origin(verb),
            at,
            lines,
        }
    }

    fn reject(&self, line: usize, message: &str) -> OpErr {
        reject_at(line, &self.file.path, message)
    }

    fn conflict(&self, conflict: ConflictError) -> OpErr {
        let (code, message, path) = format_conflict(&self.buf.rel_path, conflict);
        (code, format!("line {}: {message}", self.file_line), path)
    }

    fn tag(&self) -> String {
        format!("{}@v{}", self.file.path, self.buf.version)
    }

    fn locate(&self, where_text: &str, line: usize) -> Result<usize, OpErr> {
        let mut hits = Vec::new();
        for (index, text) in self.buf.lines.iter().enumerate() {
            if text.contains(where_text) {
                hits.push(index + 1);
            }
        }
        let head = format!(
            "{}where|{where_text} located {} lines in {}",
            self.prefix,
            hits.len(),
            self.tag()
        );
        let message = match hits.as_slice() {
            [only] => return Ok(*only),
            [] => format!("{head}; {}", self.near_hint(where_text)),
            _ => format!(
                "{head}; write text that only one of these lines contains:\n{}",
                without_final_newline(&list_lines(&self.buf.lines, &hits))
            ),
        };
        Err(self.reject(line, &message))
    }

    /// The end of the message for a `where|` that located no line.
    fn near_hint(&self, where_text: &str) -> String {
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
        if near.is_empty() {
            return "the text is literal and case-sensitive, and one line must contain it"
                .to_string();
        }
        format!(
            "these lines contain it with a different case or spacing, write the text as the line has it:\n{}",
            without_final_newline(&list_lines(&self.buf.lines, &near))
        )
    }

    fn span(
        &self,
        (start, end): (usize, usize),
        (first, last): (&str, &str),
        line: usize,
    ) -> Result<(usize, usize), OpErr> {
        let version = self.file.version.unwrap_or(self.buf.version);
        let (from, to, _) = self
            .buf
            .rebase_span(version, start, end)
            .map_err(|conflict| self.conflict(conflict))?;
        let mut failed = Vec::new();
        if !self.buf.lines[from - 1].contains(first) {
            failed.push(format!("first|{first} is not in line {from}"));
        }
        if !self.buf.lines[to - 1].contains(last) {
            failed.push(format!("last|{last} is not in line {to}"));
        }
        if failed.is_empty() {
            return Ok((from, to));
        }
        let mut message = format!(
            "anchor mismatch in {}@v{}: {}; the checked lines read now:\n",
            self.file.path,
            self.buf.version,
            failed.join(", ")
        );
        let mut checked = vec![from];
        if to != from {
            checked.push(to);
        }
        for number in checked {
            let _ = writeln!(message, "{number}|{}", self.buf.lines[number - 1]);
        }
        Err(self.reject(line, message.trim_end()))
    }

    /// `line` is the program line of the head of the target.
    fn target(&self, target: &Target, line: usize) -> Result<(usize, usize), OpErr> {
        let where_line = line + target.where_offset().unwrap_or(0);
        match target {
            Target::Lines {
                start,
                end,
                first,
                last,
            } => self.span((*start, *end), (first, last), line),
            Target::Line { where_text } => {
                let found = self.locate(where_text, where_line)?;
                Ok((found, found))
            }
            Target::Block { kind, where_text } => {
                let found = self.locate(where_text, where_line)?;
                select_block(&self.buf.lines, found, domain_kind(*kind)).map_err(|message| {
                    self.reject(
                        line,
                        &format!(
                            "block {} where|{where_text} in {}: {message}; the located line:\n{found}|{}",
                            format!("{kind:?}").to_lowercase(),
                            self.tag(),
                            self.buf.lines[found - 1]
                        ),
                    )
                })
            }
        }
    }

    fn place(&self, place: &Place, line: usize) -> Result<usize, OpErr> {
        match place {
            Place::Before(target) => Ok(self.target(target, line)?.0),
            Place::After(target) => Ok(self.target(target, line)?.1 + 1),
            Place::BeforeFirstLine => Ok(1),
            Place::AfterLastLine => Ok(self.buf.lines.len() + 1),
        }
    }
}

fn domain_kind(kind: BlockKind) -> DomainKind {
    match kind {
        BlockKind::Indent => DomainKind::Indent,
        BlockKind::Brace => DomainKind::Brace,
        BlockKind::Bracket => DomainKind::Bracket,
        BlockKind::Paren => DomainKind::Paren,
        BlockKind::Para => DomainKind::Para,
    }
}

fn reject_at(statement: usize, path: &str, message: &str) -> OpErr {
    (
        2,
        format!("line {statement}: {message}\n"),
        Some(path.to_string()),
    )
}

/// Lines `N|text` for the numbered lines, at most `LISTED_LINES_CAP` of
/// them, then a line that counts the rest.
fn list_lines(lines: &[String], numbers: &[usize]) -> String {
    let mut text = String::new();
    for number in numbers.iter().take(LISTED_LINES_CAP) {
        let _ = writeln!(text, "{number}|{}", lines[number - 1]);
    }
    if numbers.len() > LISTED_LINES_CAP {
        let _ = writeln!(text, "... and {} more", numbers.len() - LISTED_LINES_CAP);
    }
    text
}

/// The text of a listing, without the line end that `reject_at` adds.
fn without_final_newline(text: &str) -> &str {
    text.strip_suffix('\n').unwrap_or(text)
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

/// Each file of a statement, with the program line that names it.
fn files_of(statement: &Statement) -> Vec<(&FileRef, usize)> {
    let line = statement.line;
    match &statement.verb {
        Verb::Replace { file, .. } | Verb::Delete { file, .. } | Verb::Insert { file, .. } => {
            vec![(file, line + 1)]
        }
        Verb::Move {
            file,
            target,
            to_file,
            ..
        } => vec![(file, line + 1), (to_file, line + 2 + target.line_count())],
        Verb::Sub { files, .. } => {
            let mut named = Vec::new();
            for file in files {
                named.push((file, line + 1));
            }
            named
        }
    }
}

/// One reply for the failed statements, in program order. The code and
/// the path come from the first failure.
fn join_failures(failures: Vec<OpErr>) -> OpErr {
    let mut message = String::new();
    let mut first = None;
    for (code, text, path) in failures {
        message.push_str(&text);
        if !message.ends_with('\n') {
            message.push('\n');
        }
        if first.is_none() {
            first = Some((code, path));
        }
    }
    let (code, path) = first.unwrap_or((2, None));
    (code, message, path)
}

fn join_lines(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn describe_pair(one: &Origin, other: &Origin) -> String {
    let (later, earlier) = if one.statement >= other.statement {
        (one, other)
    } else {
        (other, one)
    };
    format!(
        "line {}: {} and {} at line {}",
        later.statement, later.verb, earlier.verb, earlier.statement
    )
}

fn check_overlaps(plan: &mut Plan) -> Result<(), OpErr> {
    plan.ranges.sort_by(|left, right| {
        (&left.origin.rel, left.start).cmp(&(&right.origin.rel, right.start))
    });
    plan.gaps
        .sort_by(|left, right| (&left.origin.rel, left.at).cmp(&(&right.origin.rel, right.at)));
    for pair in plan.ranges.windows(2) {
        let [first, second] = pair else { continue };
        if first.origin.rel == second.origin.rel && second.start <= first.end {
            let message = format!(
                "{} change the same line, {}:{}\n",
                describe_pair(&first.origin, &second.origin),
                second.origin.path,
                second.start
            );
            return Err((2, message, Some(second.origin.path.clone())));
        }
    }
    for pair in plan.gaps.windows(2) {
        let [first, second] = pair else { continue };
        if first.origin.rel == second.origin.rel && first.at == second.at {
            let message = format!(
                "{} insert at the same place, {} before line {}\n",
                describe_pair(&first.origin, &second.origin),
                first.origin.path,
                first.at
            );
            return Err((2, message, Some(first.origin.path.clone())));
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

fn gap_inside(gap: &GapEdit, range: &RangeEdit) -> OpErr {
    let path = &gap.origin.path;
    let (start, end, at) = (range.start, range.end, gap.at);
    let message = if gap.origin.statement == range.origin.statement {
        format!(
            "line {}: {} destination in {path} before line {at} is inside its own source lines {start}..{end}\n",
            gap.origin.statement, gap.origin.verb
        )
    } else {
        format!(
            "{}: the place before line {at} of {path} is inside lines {start}..{end}\n",
            describe_pair(&gap.origin, &range.origin)
        )
    };
    (2, message, Some(path.clone()))
}

struct SubJob<'a> {
    /// Program line of the statement.
    statement: usize,
    files: &'a [FileRef],
    scope: &'a Scope,
    find: &'a str,
    with: &'a str,
    expect: usize,
}

impl SubJob<'_> {
    fn file_line(&self) -> usize {
        self.statement + 1
    }

    fn scope_line(&self) -> usize {
        self.statement + 2
    }

    fn find_line(&self) -> usize {
        self.scope_line() + self.scope.line_count()
    }

    fn expect_line(&self) -> usize {
        self.find_line() + 2
    }
}

/// The matches of one file in a `sub`, for the count check and its hint.
struct FileCount<'a> {
    tag: String,
    path: &'a str,
    lines: &'a [String],
    count: usize,
    /// Numbers of the lines that have a match.
    matched: Vec<usize>,
    /// Occurrences of the pattern text, read as literal text.
    literal: usize,
}

impl<S: FileStore> Workspace<S> {
    /// Stage a program as one transaction, or stage nothing.
    pub fn exec(
        &mut self,
        source: &str,
        actor: &str,
        intent: &str,
        full_diff: bool,
    ) -> (Response, Vec<Event>) {
        let program = match tx_lang::parse(source) {
            Ok(program) => program,
            Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
        };
        match self.plan_program(&program) {
            Ok(plan) => {
                let ops = self.build_ops(&plan);
                let staged = match self.stage_batch(&ops, actor, intent, None, true) {
                    Ok(staged) => staged,
                    Err(failure) => return failure,
                };
                let report = self.render_report(&program, &plan, &staged, full_diff);
                self.finish_batch(staged, actor, report)
            }
            Err((code, message, path)) => {
                let events = if code == 2 {
                    self.record_rejected_batch(actor, &message, path)
                } else {
                    vec![]
                };
                (Response::err(code, message), events)
            }
        }
    }

    /// Load the files of each statement. A statement with a file that
    /// does not load has its failure here, and `tx` resolves it no further.
    fn load_program_files(&mut self, program: &Program) -> Vec<Option<OpErr>> {
        let mut failures = Vec::new();
        for statement in &program.statements {
            failures.push(self.load_statement_files(statement));
        }
        failures
    }

    fn load_statement_files(&mut self, statement: &Statement) -> Option<OpErr> {
        for (file, line) in files_of(statement) {
            let rel = match self.store.resolve_rel_path(&file.path) {
                Ok(rel) => rel,
                Err(err) => return Some((3, format!("line {line}: {err}\n"), None)),
            };
            let Err((code, message)) = self.ensure_loaded(&rel) else {
                continue;
            };
            let text = if code == 3 && !self.store.exists(&rel) {
                format!(
                    "line {line}: file {} does not exist; a path is relative to the workspace root\n",
                    file.path
                )
            } else {
                format!("line {line}: file {}: {}\n", file.path, message.trim_end())
            };
            return Some((code, text, None));
        }
        None
    }

    /// Resolve every statement. Each failed statement gives one failure,
    /// and the overlap check runs only when none failed.
    fn plan_program(&mut self, program: &Program) -> Result<Plan, OpErr> {
        let load_failures = self.load_program_files(program);
        let mut plan = Plan::default();
        let mut failures = Vec::new();
        for (statement, load_failure) in program.statements.iter().zip(load_failures) {
            if let Some(failure) = load_failure {
                failures.push(failure);
                continue;
            }
            match self.plan_statement(statement) {
                Ok(planned) => {
                    plan.ranges.extend(planned.ranges);
                    plan.gaps.extend(planned.gaps);
                }
                Err(failure) => failures.push(failure),
            }
        }
        if !failures.is_empty() {
            return Err(join_failures(failures));
        }
        check_overlaps(&mut plan)?;
        Ok(plan)
    }

    fn site<'a>(
        &'a self,
        statement: usize,
        (file, file_line): (&'a FileRef, usize),
        prefix: &'static str,
    ) -> Result<Site<'a>, OpErr> {
        let rel = self
            .store
            .resolve_rel_path(&file.path)
            .map_err(|err| (3, format!("line {file_line}: {err}\n"), None))?;
        let Some(buf) = self.buffers.get(&rel) else {
            let message = format!("line {file_line}: file {} is not loaded\n", file.path);
            return Err((3, message, None));
        };
        Ok(Site {
            statement,
            file,
            file_line,
            prefix,
            rel,
            buf,
        })
    }

    fn plan_statement(&self, statement: &Statement) -> Result<Plan, OpErr> {
        let line = statement.line;
        let mut plan = Plan::default();
        match &statement.verb {
            Verb::Replace { file, target, with } => {
                let site = self.site(line, (file, line + 1), "")?;
                let span = site.target(target, line + 2)?;
                plan.ranges
                    .push(site.range_edit("replace", span, with.clone()));
            }
            Verb::Delete { file, target } => {
                let site = self.site(line, (file, line + 1), "")?;
                let span = site.target(target, line + 2)?;
                plan.ranges
                    .push(site.range_edit("delete", span, Vec::new()));
            }
            Verb::Insert { file, place, with } => {
                let site = self.site(line, (file, line + 1), "")?;
                let at = site.place(place, line + 2)?;
                plan.gaps.push(site.gap_edit("insert", at, with.clone()));
            }
            Verb::Move {
                file,
                target,
                to_file,
                to_place,
            } => {
                let to_line = line + 2 + target.line_count();
                let from = self.site(line, (file, line + 1), "")?;
                let to = self.site(line, (to_file, to_line), "to ")?;
                let (start, end) = from.target(target, line + 2)?;
                let at = to.place(to_place, to_line + 1)?;
                let moved = from.buf.lines[start - 1..end].to_vec();
                plan.ranges
                    .push(from.range_edit("move", (start, end), Vec::new()));
                plan.gaps.push(to.gap_edit("move", at, moved));
            }
            Verb::Sub {
                files,
                scope,
                find,
                with,
                expect,
            } => {
                let job = SubJob {
                    statement: line,
                    files,
                    scope,
                    find,
                    with,
                    expect: *expect,
                };
                plan.ranges = self.plan_sub(&job)?;
            }
        }
        Ok(plan)
    }

    fn plan_sub(&self, job: &SubJob<'_>) -> Result<Vec<RangeEdit>, OpErr> {
        let regex = Regex::new(job.find).map_err(|err| {
            let escaped = regex::escape(job.find);
            let mut message = format!(
                "line {}: find|{} is not a valid pattern: {err}\n",
                job.find_line(),
                job.find
            );
            if escaped != job.find {
                let _ = writeln!(
                    message,
                    "find| is a regular expression; for literal text write `find|{escaped}`"
                );
            }
            (3, message, None)
        })?;
        let mut edits = Vec::new();
        let mut counts = Vec::new();
        for file in job.files {
            let site = self.site(job.statement, (file, job.file_line()), "")?;
            let (from, to) = match job.scope {
                Scope::AllLines => (1, site.buf.lines.len()),
                Scope::Target(target) => site.target(target, job.scope_line())?,
            };
            counts.push(scan_site(&site, &regex, job, (from, to), &mut edits));
        }
        check_sub_counts(job, &counts, &edits)?;
        Ok(edits)
    }

    fn build_ops(&self, plan: &Plan) -> Vec<EditOp> {
        let mut ops = Vec::new();
        for gap in plan.gaps.iter().rev() {
            ops.push(self.gap_op(gap));
        }
        for range in plan.ranges.iter().rev() {
            if !range.claim_only {
                ops.push(self.range_op(range));
            }
        }
        ops
    }

    fn gap_op(&self, gap: &GapEdit) -> EditOp {
        let buf = &self.buffers[&gap.origin.rel];
        let line_count = buf.lines.len();
        // A gap past the last line has no line to sit before. The empty
        // file is the one case where `before:1` has no anchor line.
        let pos = if gap.at <= line_count || line_count == 0 {
            format!("before:{}", gap.at)
        } else {
            format!("after:{line_count}")
        };
        EditOp::Insert {
            path: gap.origin.path.clone(),
            version: buf.version,
            pos,
            r#match: None,
            raw: true,
            text: join_lines(&gap.lines),
        }
    }

    fn range_op(&self, range: &RangeEdit) -> EditOp {
        let path = range.origin.path.clone();
        let version = self.buffers[&range.origin.rel].version;
        let (start, end) = (Some(range.start), Some(range.end));
        if range.lines.is_empty() {
            return EditOp::Delete {
                path,
                version,
                start,
                end,
                start_match: None,
                end_match: None,
                block: None,
                r#match: None,
            };
        }
        EditOp::Replace {
            path,
            version,
            start,
            end,
            start_match: None,
            end_match: None,
            block: None,
            r#match: None,
            text: join_lines(&range.lines),
        }
    }
}

/// Substitute in the lines `from..=to` of one file.
fn scan_site<'a>(
    site: &Site<'a>,
    regex: &Regex,
    job: &SubJob<'_>,
    (from, to): (usize, usize),
    edits: &mut Vec<RangeEdit>,
) -> FileCount<'a> {
    let mut found = FileCount {
        tag: site.tag(),
        path: &site.file.path,
        lines: &site.buf.lines,
        count: 0,
        matched: Vec::new(),
        literal: 0,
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
        let replaced = regex.replace_all(text, job.with).into_owned();
        let mut edit = site.range_edit("sub", (number, number), vec![replaced]);
        edit.claim_only = edit.lines[0] == *text;
        edits.push(edit);
    }
    found
}

/// The files of a count, with their counts when there are several files.
fn found_in(counts: &[FileCount<'_>]) -> String {
    let mut listing = String::new();
    for (index, found) in counts.iter().enumerate() {
        if index > 0 {
            listing.push_str(", ");
        }
        listing.push_str(found.path);
        if counts.len() > 1 {
            let _ = write!(listing, " ({})", found.count);
        }
    }
    listing
}

/// Lines with a match under one `PATH@vN` header for each file. The cap
/// is for all files together.
fn list_matches(counts: &[FileCount<'_>]) -> String {
    let mut text = String::new();
    let mut shown = 0;
    let mut total = 0;
    for found in counts {
        total += found.matched.len();
        if found.matched.is_empty() || shown == LISTED_LINES_CAP {
            continue;
        }
        let _ = writeln!(text, "{}", found.tag);
        for number in &found.matched {
            if shown == LISTED_LINES_CAP {
                break;
            }
            let _ = writeln!(text, "{number}|{}", found.lines[number - 1]);
            shown += 1;
        }
    }
    if total > LISTED_LINES_CAP {
        let _ = writeln!(text, "... and {} more", total - LISTED_LINES_CAP);
    }
    text
}

/// What to write when the pattern found no match.
fn zero_match_hint(find: &str, counts: &[FileCount<'_>]) -> String {
    let escaped = regex::escape(find);
    let mut literal = 0;
    for found in counts {
        literal += found.literal;
    }
    if literal == 0 || escaped == find {
        return "find| is a regular expression and is case-sensitive".to_string();
    }
    let times = if literal == 1 {
        "1 time".to_string()
    } else {
        format!("{literal} times")
    };
    format!(
        "find| is a regular expression, and the same characters as literal text occur {times}; write `find|{escaped}` and `expect {literal}`"
    )
}

fn expect_message(job: &SubJob<'_>, counts: &[FileCount<'_>], total: usize) -> String {
    let head = format!(
        "expect {}, found {total} in {}",
        job.expect,
        found_in(counts)
    );
    if total == 0 {
        return format!("{head}; {}", zero_match_hint(job.find, counts));
    }
    format!(
        "{head}; write `expect {total}`, or narrow the scope or the pattern. The lines with a match:\n{}",
        without_final_newline(&list_matches(counts))
    )
}

fn check_sub_counts(
    job: &SubJob<'_>,
    counts: &[FileCount<'_>],
    edits: &[RangeEdit],
) -> Result<(), OpErr> {
    let mut total = 0;
    for found in counts {
        total += found.count;
    }
    let first_path = counts.first().map_or("", |found| found.path);
    if total != job.expect {
        let message = expect_message(job, counts, total);
        return Err(reject_at(job.expect_line(), first_path, &message));
    }
    if counts.len() > 1 {
        for found in counts {
            if found.count == 0 {
                let message = format!(
                    "find|{} has 0 matches in {}; remove the file or change the pattern",
                    job.find, found.path
                );
                return Err(reject_at(job.file_line(), found.path, &message));
            }
        }
    }
    let mut changed = false;
    for edit in edits {
        changed |= !edit.claim_only;
    }
    if !changed {
        let mut paths = String::new();
        for (index, found) in counts.iter().enumerate() {
            if index > 0 {
                paths.push_str(", ");
            }
            paths.push_str(found.path);
        }
        let message = format!("sub changes nothing in {paths}; find and with give the same text");
        return Err(reject_at(job.find_line(), first_path, &message));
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
        staged: &StagedBatch,
        full_diff: bool,
    ) -> String {
        let mut out = String::new();
        for statement in &program.statements {
            let Some((header, view)) = self.statement_report(statement, plan) else {
                continue;
            };
            let tx_id = staged.tx_id;
            let _ = writeln!(out, "OK tx#{tx_id} line {}: {header}", statement.line);
            if !full_diff {
                out.push_str(&view);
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

    fn statement_report(&self, statement: &Statement, plan: &Plan) -> Option<(String, String)> {
        let line = statement.line;
        let range = plan
            .ranges
            .iter()
            .find(|edit| edit.origin.statement == line);
        let gap = plan.gaps.iter().find(|edit| edit.origin.statement == line);
        match &statement.verb {
            Verb::Sub { files, expect, .. } => {
                Some((self.sub_report(files, *expect), String::new()))
            }
            Verb::Replace { .. } | Verb::Delete { .. } => Some(self.range_report(plan, range?)),
            Verb::Insert { .. } => Some(self.gap_report(plan, gap?, None)),
            Verb::Move { .. } => Some(self.gap_report(plan, gap?, Some(range?))),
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
        (
            format!("replace {tag} {label} (+{new_len} -{old_len})"),
            view,
        )
    }

    /// Report an insert, or a move when `source` holds its source range.
    fn gap_report(
        &self,
        plan: &Plan,
        gap: &GapEdit,
        source: Option<&RangeEdit>,
    ) -> (String, String) {
        let start = final_start(plan, &gap.origin.rel, gap.at, true);
        let length = gap.lines.len();
        let tag = self.tag(&gap.origin);
        let label = span_label(start, length);
        let view = self.buffers[&gap.origin.rel].boundary_view(start, length);
        let Some(from) = source else {
            return (format!("insert {tag} {label} (+{length})"), view);
        };
        let from_tag = self.tag(&from.origin);
        (
            format!("move {length} lines {from_tag} -> {tag} {label}"),
            view,
        )
    }

    fn sub_report(&self, files: &[FileRef], count: usize) -> String {
        let mut report = format!("sub {} in", substitutions_label(count));
        for file in files {
            let Ok(rel) = self.store.resolve_rel_path(&file.path) else {
                continue;
            };
            let _ = write!(report, " {}@v{}", file.path, self.buffers[&rel].version);
        }
        report
    }
}

#[cfg(test)]
#[path = "exec_tests.rs"]
mod tests;
