//! Run a `tx exec` program as one atomic transaction.
//!
//! Every call resolves against the buffers as they stand before the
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

use crate::edit::{EditOp, StagedTx, format_conflict};
use crate::locate;
use crate::pattern::plan_matches;
use crate::store::{FileStore, write_refusal};
use crate::workspace::Workspace;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tx_domain::buffer::{Buffer, ConflictError};
use tx_domain::protocol::{Event, Response};
use tx_lang::{Arg, Call, Place, Program, Target, Verb};
use tx_lang::{Diagnostic, render_rejection};

#[derive(Clone)]
struct Origin {
    /// The index of the call in the program.
    call: usize,
    /// The program line of the call, for the texts.
    line: usize,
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
    /// A line of a pattern `replace` that has a match but no change. It claims the line for
    /// the overlap check and is never staged.
    claim_only: bool,
}

/// The gap before line `at` that an edit fills. `at` is one past the
/// last line for the end of the file.
struct GapEdit {
    origin: Origin,
    at: usize,
    /// The gap is `at="bottom"` of an empty file. It follows an
    /// `at="top"` gap at the same `at`.
    empty_tail: bool,
    lines: Vec<String>,
}

#[derive(Default)]
struct Plan {
    ranges: Vec<RangeEdit>,
    gaps: Vec<GapEdit>,
    /// Each pattern `replace`: the index of its call, its files, and the text of its
    /// `OK` line after the file names.
    matches: Vec<(usize, Vec<Origin>, String)>,
    /// Each `delete_file`, with the line count of its file.
    deletes: Vec<(Origin, usize)>,
    /// Each `rename_file`: its old path and its new path.
    renames: Vec<(Origin, Origin)>,
}

/// A call that tx refuses.
pub(crate) struct Failure {
    code: i32,
    path: Option<String>,
    diagnostic: Diagnostic,
}

impl Failure {
    pub(crate) fn new(code: i32, path: Option<&str>, diagnostic: Diagnostic) -> Self {
        Self {
            code,
            path: path.map(str::to_string),
            diagnostic,
        }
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
        let help = match &path {
            Some(path) => format!("read the file with `tx peek {path}`, then write the call again"),
            None => "read the file again, then write the call again".to_string(),
        };
        diagnostic = diagnostic
            .note("the lines of the file now")
            .note_lines(rest)
            .help(help);
    }
    Failure::new(code, path.as_deref(), diagnostic)
}

fn path_failure(file: &Arg<String>, reason: &str) -> Failure {
    let diagnostic = Diagnostic::new(file.line, reason.trim())
        .note("a path is relative to the workspace root")
        .help("write a path below the workspace root");
    Failure::new(3, None, diagnostic)
}

fn missing_file(file: &Arg<String>) -> Failure {
    let diagnostic = Diagnostic::new(file.line, format!("file {} does not exist", file.value))
        .note("a path is relative to the workspace root");
    Failure::new(3, None, diagnostic)
}

fn unloadable_file(file: &Arg<String>, reason: &str) -> Failure {
    let headline = format!("file {} cannot be loaded", file.value);
    let diagnostic = Diagnostic::new(file.line, headline).note(reason.trim());
    Failure::new(3, None, diagnostic)
}

/// One file of one call, with the buffer before the program.
struct Site<'a> {
    call: usize,
    line: usize,
    file: &'a Arg<String>,
    rel: PathBuf,
    buf: &'a Buffer,
}

impl Site<'_> {
    fn origin(&self, verb: &'static str) -> Origin {
        Origin {
            call: self.call,
            line: self.line,
            verb,
            path: self.file.value.clone(),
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
            // Only the end of an empty file is below `at="top"` at line 1.
            empty_tail: false,
            lines,
        }
    }

    fn reject(&self, diagnostic: Diagnostic) -> Failure {
        Failure::new(3, Some(&self.file.value), diagnostic)
    }

    fn conflict(&self, conflict: ConflictError) -> Failure {
        text_failure(
            self.file.line,
            format_conflict(&self.buf.rel_path, conflict),
        )
    }

    fn place(
        &self,
        verb: &'static str,
        place: &Place,
        lines: Vec<String>,
    ) -> Result<GapEdit, Failure> {
        let at = locate::place(&self.buf.lines, place, &self.file.value)
            .map_err(|diagnostic| self.reject(diagnostic))?;
        let mut gap = self.gap_edit(verb, at, lines);
        gap.empty_tail = matches!(place, Place::Bottom) && self.buf.lines.is_empty();
        Ok(gap)
    }
}

/// Each path that a call names.
fn files_of(call: &Call) -> Vec<&Arg<String>> {
    match &call.verb {
        Verb::Replace { file, .. }
        | Verb::Delete { file, .. }
        | Verb::Insert { file, .. }
        | Verb::Create { file, .. }
        | Verb::DeleteFile { file } => vec![file],
        Verb::RenameFile { file, to } => vec![file, to],
        Verb::Move { file, to, .. } => std::iter::once(file).chain(to).collect(),
        Verb::ReplaceMatches { files, .. } => files.iter().collect(),
    }
}

/// The paths that a program names, or `None` when it does not parse.
pub(crate) fn program_paths(source: &str) -> Option<Vec<String>> {
    let program = tx_lang::parse(source).ok()?;
    let mut paths = Vec::new();
    for call in &program.calls {
        for file in files_of(call) {
            paths.push(file.value.clone());
        }
    }
    Some(paths)
}

/// Whether the program makes a file, which must see every staged new file.
pub(crate) fn program_creates(source: &str) -> bool {
    let Ok(program) = tx_lang::parse(source) else {
        return false;
    };
    program
        .calls
        .iter()
        .any(|call| new_path(&call.verb).is_some())
}

/// The path at which a call makes a file.
fn new_path(verb: &Verb) -> Option<&Arg<String>> {
    match verb {
        Verb::Create { file, .. } => Some(file),
        Verb::RenameFile { to, .. } => Some(to),
        _ => None,
    }
}

/// A move whose `to` resolves to the path of its `file`.
fn to_is_file(to: &Arg<String>) -> Failure {
    let diagnostic = Diagnostic::new(to.line, "to is the same path as file")
        .help("remove this line; with no to, the lines stay in the same file");
    Failure::new(3, Some(&to.value), diagnostic)
}

/// A call that edits a file that an earlier call of the program makes.
fn edits_new_file(file: &Arg<String>) -> Failure {
    let diagnostic = Diagnostic::new(file.line, format!("this program creates {}", file.value))
        .help("write all lines of the new file in its `create`, or edit a renamed file in a second program");
    Failure::new(3, Some(&file.value), diagnostic)
}

/// A file that one call names twice, with two spellings of its path.
fn path_twice(file: &Arg<String>) -> Failure {
    let diagnostic = Diagnostic::new(file.line, "path named twice").help("write each path once");
    Failure::new(3, Some(&file.value), diagnostic)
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

/// The later call of two, then the earlier one.
fn order<'a>(one: &'a Origin, other: &'a Origin) -> (&'a Origin, &'a Origin) {
    if one.call >= other.call {
        (one, other)
    } else {
        (other, one)
    }
}

/// Two calls that collide. The diagnostic marks the first line of the later
/// call and names the earlier one.
fn collision(later: &Origin, earlier: &Origin, headline: String, help: &str) -> Failure {
    let diagnostic = Diagnostic::new(later.line, headline)
        .label("this call")
        .note(format!(
            "the other call is the {} at program line {}",
            earlier.verb, earlier.line
        ))
        .help(help);
    Failure::new(3, Some(&later.path), diagnostic)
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
            let help = "write one call for that line, or change the target of one call";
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
            let help = "write one call for that place, or change the place of one call";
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

/// No other call of the program may change a file that a call deletes or
/// renames: the deletion would drop its lines.
fn check_deletes(plan: &Plan) -> Result<(), Failure> {
    let whole_files = || {
        let deletes = plan.deletes.iter().map(|(origin, _)| origin);
        deletes.chain(plan.renames.iter().map(|(from, _)| from))
    };
    for deleted in whole_files() {
        let ranges = plan.ranges.iter().map(|edit| &edit.origin);
        let gaps = plan.gaps.iter().map(|edit| &edit.origin);
        for other in ranges.chain(gaps).chain(whole_files()) {
            if other.rel != deleted.rel || other.call == deleted.call {
                continue;
            }
            let (later, earlier) = order(deleted, other);
            let headline = format!(
                "{} and {} change the same file, {}",
                later.verb, earlier.verb, later.path
            );
            let help = format!(
                "stage the other call first, then write {} in a second program",
                deleted.verb
            );
            return Err(collision(later, earlier, headline, &help));
        }
    }
    Ok(())
}

fn gap_inside(gap: &GapEdit, range: &RangeEdit) -> Failure {
    let path = &gap.origin.path;
    let (start, end, at) = (range.start, range.end, gap.at);
    if gap.origin.call == range.origin.call {
        let diagnostic = Diagnostic::new(
            gap.origin.line,
            format!(
                "{} destination in {path} before line {at} is inside its own source lines {start}..{end}",
                gap.origin.verb
            ),
        )
        .label("this call")
        .help("write a destination outside the lines that the call moves");
        return Failure::new(3, Some(path), diagnostic);
    }
    let (later, earlier) = order(&gap.origin, &range.origin);
    let headline = format!(
        "the place of {} before line {at} of {path} is inside lines {start}..{end} of {}",
        gap.origin.verb, range.origin.verb
    );
    let help = "write one call for these lines, or change the place or the target";
    collision(later, earlier, headline, help)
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
        let program = match tx_lang::parse(source) {
            Ok(program) => program,
            Err(err) => {
                let text = format!("{}\n", render_rejection(&[err]));
                return (Response::err(3, text), vec![]);
            }
        };
        match self.plan_program(&program, actor) {
            Ok(plan) => {
                let ops = self.build_ops(&plan);
                let staged = match self.stage_tx(&ops, actor, intent, source) {
                    Ok(staged) => staged,
                    Err(failure) => return failure,
                };
                let report = self.render_report(&program, &plan, &staged, full_diff);
                self.finish_tx(staged, report)
            }
            Err(failures) => self.reject_program(source, actor, failures),
        }
    }

    /// The reply for the failed calls. The code and the path come
    /// from the first failure. The event keeps the whole reply.
    fn reject_program(
        &mut self,
        source: &str,
        actor: &str,
        failures: Vec<Failure>,
    ) -> (Response, Vec<Event>) {
        let code = failures.first().map_or(3, |failure| failure.code);
        let path = failures.first().and_then(|failure| failure.path.clone());
        let diagnostics: Vec<Diagnostic> = failures
            .into_iter()
            .map(|failure| failure.diagnostic.with_source(source))
            .collect();
        let text = format!("{}\n", render_rejection(&diagnostics));
        let events = if path.is_some() {
            self.record_rejected_edit(actor, &text, path)
        } else {
            vec![]
        };
        (Response::err(code, text), events)
    }

    /// Load the files of each call. A call with a file that does not load has
    /// its failure here, and `tx` resolves it no further.
    fn load_program_files(&mut self, program: &Program) -> Vec<Option<Failure>> {
        let mut loaded = BTreeSet::new();
        let mut failures = Vec::new();
        for call in &program.calls {
            failures.push(self.load_call_files(call, &mut loaded));
        }
        failures
    }

    fn load_call_files(&mut self, call: &Call, loaded: &mut BTreeSet<PathBuf>) -> Option<Failure> {
        for file in files_of(call) {
            let rel = match self.store.resolve_rel_path(&file.value) {
                Ok(rel) => rel,
                Err(err) => return Some(path_failure(file, &err)),
            };
            if let Some(refusal) = write_refusal(&rel, &file.value) {
                return Some(Failure::new(3, None, Diagnostic::new(file.line, refusal)));
            }
            // The new path is the last one that such a call names.
            if new_path(&call.verb).is_some_and(|path| std::ptr::eq(path, file)) {
                return self.open_new_file(rel, file, loaded);
            }
            if loaded.contains(&rel) {
                let made_here = self
                    .buffers
                    .get(&rel)
                    .is_some_and(|buf| buf.is_new() && !buf.is_dirty());
                if made_here {
                    return Some(edits_new_file(file));
                }
                continue;
            }
            let Err((code, message)) = self.ensure_loaded(&rel) else {
                loaded.insert(rel);
                continue;
            };
            let failure = if code == 4 {
                text_failure(file.line, (code, message, None))
            } else if self.store.exists(&rel) {
                unloadable_file(file, &message)
            } else {
                missing_file(file)
            };
            return Some(failure);
        }
        None
    }

    /// Give a `create` or a `rename_file` an empty buffer for its new file. The
    /// file must exist neither on disk nor in a staged tx, and no other
    /// call of the program may name it before.
    fn open_new_file(
        &mut self,
        rel: PathBuf,
        file: &Arg<String>,
        loaded: &mut BTreeSet<PathBuf>,
    ) -> Option<Failure> {
        if let Some(reason) = self.deleted_reason(&rel) {
            let diagnostic = Diagnostic::new(file.line, reason)
                .help("commit the deletion first, or undo it and edit the file");
            return Some(Failure::new(3, Some(&file.value), diagnostic));
        }
        let staged = self.buffers.get(&rel).is_some_and(Buffer::is_dirty);
        // A case-insensitive disk would map both paths to one file, so a case twin counts as taken.
        let key = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        // A deleted file is on disk until its commit, so it still takes its path.
        let new_paths = self
            .buffers
            .iter()
            .filter(|(_, buf)| buf.is_new() && buf.is_dirty() || buf.deleted)
            .map(|(path, _)| path);
        let wanted = key(&rel);
        let mut twin = false;
        for other in loaded
            .iter()
            .map(|path| key(path))
            .chain(new_paths.map(|path| key(path)))
        {
            // A parent or a child of a new file cannot reach the disk with it.
            twin |= other.starts_with(&wanted) || wanted.starts_with(&other);
        }
        if loaded.contains(&rel) || staged || twin || self.store.exists(&rel) {
            let diagnostic = Diagnostic::new(file.line, format!("{} exists", file.value))
                .help("write a path that no file has, or edit the file with another verb");
            return Some(Failure::new(3, Some(&file.value), diagnostic));
        }
        if !self.buffers.get(&rel).is_some_and(Buffer::is_new) {
            // The path can have had a file whose versions are still held.
            let mut buf = Buffer::new_file(rel.clone());
            if let Some(old) = self.buffers.get(&rel) {
                buf.version = old.version.saturating_add(2);
                buf.base_version = buf.version;
            }
            self.jump_past_stale_reads(&mut buf);
            self.buffers.insert(rel.clone(), buf);
        }
        loaded.insert(rel);
        None
    }

    /// Resolve every call. Each failed call gives one failure, and the
    /// overlap check runs only when none failed.
    fn plan_program(&mut self, program: &Program, actor: &str) -> Result<Plan, Vec<Failure>> {
        let load_failures = self.load_program_files(program);
        let mut plan = Plan::default();
        let mut failures = Vec::new();
        let calls = program.calls.iter().zip(load_failures).enumerate();
        for (index, (call, load_failure)) in calls {
            if let Some(failure) = load_failure {
                failures.push(failure);
                continue;
            }
            if let Err(failure) = self.plan_call(index, call, actor, &mut plan) {
                failures.push(failure);
            }
        }
        if !failures.is_empty() {
            return Err(failures);
        }
        check_deletes(&plan)
            .and_then(|()| check_overlaps(&mut plan))
            .map_err(|failure| vec![failure])?;
        Ok(plan)
    }

    fn site<'a>(
        &'a self,
        (call, line): (usize, usize),
        file: &'a Arg<String>,
    ) -> Result<Site<'a>, Failure> {
        let rel = self
            .store
            .resolve_rel_path(&file.value)
            .map_err(|err| path_failure(file, &err))?;
        let Some(buf) = self.buffers.get(&rel) else {
            return Err(unloadable_file(file, "the file is not loaded"));
        };
        Ok(Site {
            call,
            line,
            file,
            rel,
            buf,
        })
    }

    fn plan_call(
        &self,
        index: usize,
        call: &Call,
        actor: &str,
        plan: &mut Plan,
    ) -> Result<(), Failure> {
        let at = (index, call.line);
        match &call.verb {
            Verb::Replace { file, target, new } => {
                let site = self.site(at, file)?;
                let span = self.target(&site, "replace", target, actor)?;
                plan.ranges
                    .push(site.range_edit("replace", span, new.value.clone()));
            }
            Verb::Delete { file, target } => {
                let site = self.site(at, file)?;
                let span = self.target(&site, "delete", target, actor)?;
                plan.ranges
                    .push(site.range_edit("delete", span, Vec::new()));
            }
            Verb::Insert { file, place, new } => {
                let site = self.site(at, file)?;
                plan.gaps
                    .push(site.place("insert", place, new.value.clone())?);
            }
            Verb::Create { file, new } => {
                let site = self.site(at, file)?;
                plan.gaps
                    .push(site.gap_edit("create", 1, new.value.clone()));
            }
            Verb::DeleteFile { file } => {
                let site = self.site(at, file)?;
                self.check_deletable(&site, actor)?;
                plan.deletes
                    .push((site.origin("delete_file"), site.buf.lines.len()));
            }
            Verb::RenameFile { file, to } => {
                let from = self.site(at, file)?;
                self.check_deletable(&from, actor)?;
                let dest = self.site(at, to)?;
                plan.renames
                    .push((from.origin("rename_file"), dest.origin("rename_file")));
            }
            Verb::Move {
                file,
                target,
                to,
                place,
            } => {
                let from = self.site(at, file)?;
                let to_file = to.as_ref().unwrap_or(file);
                let dest = self.site(at, to_file)?;
                // The parser refuses the same spelling. Two spellings can name one file.
                if to.is_some() && dest.rel == from.rel {
                    return Err(to_is_file(to_file));
                }
                let (start, end) = self.target(&from, "move", target, actor)?;
                let moved = from.buf.lines[start - 1..end].to_vec();
                plan.gaps.push(dest.place("move", place, moved)?);
                plan.ranges
                    .push(from.range_edit("move", (start, end), Vec::new()));
            }
            Verb::ReplaceMatches { files, find, new } => {
                self.plan_pattern(at, files, (find, new), plan)?;
            }
        }
        Ok(())
    }

    fn plan_pattern(
        &self,
        at: (usize, usize),
        files: &[Arg<String>],
        (find, new): (&Arg<String>, &Arg<String>),
        plan: &mut Plan,
    ) -> Result<(), Failure> {
        let mut sites = Vec::new();
        let mut seen = BTreeSet::new();
        for file in files {
            let site = self.site(at, file)?;
            if !seen.insert(site.rel.clone()) {
                return Err(path_twice(file));
            }
            sites.push(site);
        }
        let texts: Vec<_> = sites
            .iter()
            .map(|site| (site.file, site.buf.lines.as_slice()))
            .collect();
        let planned = plan_matches(&texts, find, new)?;
        for (site, runs) in sites.iter().zip(planned.files) {
            for (run, claim_only) in runs {
                let span = (run.start, run.last_line());
                let mut edit = site.range_edit("replace", span, run.new_lines);
                edit.claim_only = claim_only;
                plan.ranges.push(edit);
            }
        }
        let origins = sites.iter().map(|site| site.origin("replace")).collect();
        plan.matches.push((at.0, origins, planned.summary));
        Ok(())
    }

    /// The lines of a target. A span does not quote its middle, so it also
    /// checks that no other actor changed its lines since the actor read them.
    /// Quoted lines need no check: they matched the buffer as it is now.
    fn target(
        &self,
        site: &Site<'_>,
        verb: &str,
        target: &Target,
        actor: &str,
    ) -> Result<(usize, usize), Failure> {
        let (start, end) = locate::span(&site.buf.lines, target, verb, &site.file.value)
            .map_err(|diagnostic| site.reject(diagnostic))?;
        if matches!(target, Target::Span { .. }) {
            self.check_seen(site, (start, end), actor)?;
        }
        Ok((start, end))
    }

    /// Refuse to delete the staged work of another actor, or lines that
    /// another actor changed since the actor read the file. A symlink
    /// resolves to its target, and that is not the file that the call names.
    fn check_deletable(&self, site: &Site<'_>, actor: &str) -> Result<(), Failure> {
        let path = &site.file.value;
        if self.store.is_symlink(path) {
            let diagnostic = Diagnostic::new(site.file.line, format!("{path} is a symlink"))
                .help("write the path of the file that the link names");
            return Err(site.reject(diagnostic));
        }
        let other = self.staged_txs_on(&site.rel).find(|tx| tx.actor != actor);
        if let Some(tx) = other {
            let headline = format!("{path} has staged edits from tx#{} by {}", tx.id, tx.actor);
            let diagnostic = Diagnostic::new(site.file.line, headline)
                .help("let them commit or undo first, then write the call again");
            return Err(site.reject(diagnostic));
        }
        if site.buf.lines.is_empty() {
            return Ok(());
        }
        self.check_seen(site, (1, site.buf.lines.len()), actor)
    }

    /// Refuse lines that another actor changed since the actor read them.
    fn check_seen(
        &self,
        site: &Site<'_>,
        (start, end): (usize, usize),
        actor: &str,
    ) -> Result<(), Failure> {
        let (seen, since) = if let Some(read) = self.last_read(actor, &site.rel) {
            (read, format!("your last read at v{read}"))
        } else {
            let loaded = site.buf.base_version;
            (loaded, format!("the file loaded at v{loaded}"))
        };
        site.buf
            .check_others_since(seen, start, end, actor)
            .map_err(|mut conflict| {
                // A reload conflict ends with its own request to read.
                let reason = conflict.reason.trim_end_matches("; read the file again");
                conflict.reason =
                    format!("{reason} since {since}; read the lines again before you write them");
                site.conflict(conflict)
            })
    }

    /// Ops go bottom-up in one order for the whole file, so the first
    /// touched line only falls and rebasing skips the earlier deltas. A
    /// gap goes before a range that starts at the same line: the range
    /// then moves down over the gap.
    fn build_ops(&self, plan: &Plan) -> Vec<EditOp> {
        let mut ops = Vec::new();
        let mut gaps = plan.gaps.iter().rev().peekable();
        let mut ranges = plan.ranges.iter().rev().peekable();
        loop {
            let gap_next = match (gaps.peek(), ranges.peek()) {
                (None, None) => break,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (Some(gap), Some(range)) => {
                    (&gap.origin.rel, gap.at) >= (&range.origin.rel, range.start)
                }
            };
            if gap_next {
                let Some(gap) = gaps.next() else { break };
                ops.extend(self.gap_op(gap, &plan.gaps));
            } else {
                let Some(range) = ranges.next() else { break };
                if !range.claim_only {
                    ops.push(self.range_op(range));
                }
            }
        }
        for (origin, _) in &plan.deletes {
            let rel = origin.rel.clone();
            ops.push(EditOp::DeleteFile { rel });
        }
        for (from, to) in &plan.renames {
            let buf = &self.buffers[&from.rel];
            let mut style = buf.style();
            if !buf.is_new() {
                style.mode = Some(self.store.mode(&from.rel));
            }
            ops.push(EditOp::ReceiveFile {
                rel: to.rel.clone(),
                lines: buf.lines.clone(),
                style,
            });
            let rel = from.rel.clone();
            ops.push(EditOp::DeleteFile { rel });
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

impl<S: FileStore> Workspace<S> {
    /// One `OK` line for each call, in program order. Coordinates
    /// and versions describe the buffers after the whole program.
    fn render_report(
        &self,
        program: &Program,
        plan: &Plan,
        staged: &StagedTx,
        full_diff: bool,
    ) -> String {
        let mut out = String::new();
        for (index, call) in program.calls.iter().enumerate() {
            for (header, view) in self.call_report(index, call, plan) {
                let tx_id = staged.tx_id;
                let _ = writeln!(out, "OK tx#{tx_id} line {}: {header}", call.line);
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

    /// The report lines of a call: one for each file it edits.
    fn call_report(&self, index: usize, call: &Call, plan: &Plan) -> Vec<(String, String)> {
        let mut ranges = plan.ranges.iter().filter(|edit| edit.origin.call == index);
        let mut gaps = plan.gaps.iter().filter(|edit| edit.origin.call == index);
        match &call.verb {
            Verb::ReplaceMatches { .. } => plan
                .matches
                .iter()
                .filter(|(of, _, _)| *of == index)
                .map(|(_, origins, summary)| {
                    let tags: Vec<_> = origins.iter().map(|origin| self.tag(origin)).collect();
                    let header = format!("replace {}: {summary}", tags.join(", "));
                    (header, String::new())
                })
                .collect(),
            Verb::Replace { .. } | Verb::Delete { .. } => {
                ranges.map(|range| self.range_report(plan, range)).collect()
            }
            Verb::Insert { .. } | Verb::Create { .. } => {
                gaps.map(|gap| self.gap_report(plan, gap, None)).collect()
            }
            Verb::DeleteFile { .. } => plan
                .deletes
                .iter()
                .filter(|(origin, _)| origin.call == index)
                .map(|(origin, count)| {
                    let header = format!("delete_file {} (-{count})", self.tag(origin));
                    (header, String::new())
                })
                .collect(),
            Verb::RenameFile { .. } => plan
                .renames
                .iter()
                .filter(|(from, _)| from.call == index)
                .map(|(from, to)| {
                    let count = self.buffers[&to.rel].lines.len();
                    let header = format!(
                        "rename_file {} -> {} ({count} lines)",
                        from.path,
                        self.tag(to)
                    );
                    (header, String::new())
                })
                .collect(),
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
        let start =
            final_start(plan, &gap.origin.rel, gap.at, true) + lines_merged_above(plan, gap);
        let length = gap.lines.len();
        let tag = self.tag(&gap.origin);
        let label = span_label(start, length);
        let view = self.buffers[&gap.origin.rel].boundary_view(start, length);
        let Some(from) = source else {
            return (
                format!("{} {tag} {label} (+{length})", gap.origin.verb),
                view,
            );
        };
        let from_tag = self.tag(&from.origin);
        (
            format!("move {length} lines {from_tag} -> {tag} {label}"),
            view,
        )
    }
}

#[cfg(test)]
#[path = "exec_tests.rs"]
mod tests;
