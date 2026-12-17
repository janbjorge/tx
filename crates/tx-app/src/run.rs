//! The `tx run` use case (ADR-0013). It shows the staged edits of one agent
//! to a command, runs the command, and stages what the command changed.
//!
//! Every effect on files and processes goes through two ports: `ViewHost`
//! and `Tracked`. A command can run for minutes, so no store transaction
//! stays open while it runs.

use crate::edit::EditOp;
use crate::service::transact;
use crate::store::{FileStore, Store};
use crate::workspace::{TxRecord, TxStatus, Workspace, is_loadable};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use tx_domain::buffer::Buffer;
use tx_domain::protocol::Event;
use tx_domain::view::{
    Change, Files, Hunk, LayerOp, Manifest, SkipReason, WriteBack, is_safe_path, line_hunks,
    plan_layer, write_back,
};

/// The command that `tx run` starts: a program and its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
}

impl Command {
    fn line(&self) -> String {
        let mut line = self.program.clone();
        for arg in &self.args {
            line.push(' ');
            line.push_str(arg);
        }
        line
    }
}

/// How the command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Exited(i32),
    Signaled(i32),
    NotFound,
    NotExecutable,
}

impl fmt::Display for RunOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exited(code) => write!(formatter, "the command exited with {code}"),
            Self::Signaled(signal) => write!(formatter, "a signal stopped the command: {signal}"),
            Self::NotFound => write!(formatter, "the command was not found"),
            Self::NotExecutable => write!(formatter, "the command cannot run"),
        }
    }
}

/// The exit code of `tx run` (D9 of the plan). A failure of `tx` gives 125,
/// before the command starts and after it stops.
pub fn exit_code(outcome: Option<RunOutcome>, tx_failed: bool) -> i32 {
    if tx_failed {
        return 125;
    }
    match outcome {
        Some(RunOutcome::Exited(code)) => code,
        Some(RunOutcome::Signaled(signal)) => 128 + signal,
        Some(RunOutcome::NotFound) => 127,
        Some(RunOutcome::NotExecutable) => 126,
        None => 125,
    }
}

/// The view of one agent on disk: one private layer for the staged files and
/// one write layer for what the command changes. Methods that take an agent
/// act on the view of that agent. Each step is atomic or can run again.
pub trait ViewHost: Send + Sync {
    /// Proof that the caller holds the lock of one agent.
    type Guard;

    /// Wait until no other run of `agent` holds the lock. Other agents never
    /// wait for this lock.
    fn lock(&self, agent: &str) -> Result<Self::Guard, String>;
    /// `None` means that the manifest is missing or broken.
    fn read_manifest(&self, agent: &str) -> Result<Option<Manifest>, String>;
    /// Make the staged layer empty.
    fn reset_layer(&self, agent: &str) -> Result<(), String>;
    fn remove_manifest(&self, agent: &str) -> Result<(), String>;
    /// Run each op. An op that ran before runs again with no harm.
    fn apply(&self, agent: &str, ops: &[LayerOp]) -> Result<(), String>;
    fn write_manifest(&self, agent: &str, manifest: &Manifest) -> Result<(), String>;
    /// Run the command in the view and wait for it to end.
    fn run(&self, agent: &str, command: &Command) -> Result<RunOutcome, String>;
    /// What the commands left in the write layer since the last `clear`.
    fn changes(&self, agent: &str) -> Result<BTreeMap<PathBuf, Change>, String>;
    /// Delete these paths from the write layer.
    fn clear(&self, agent: &str, paths: &BTreeSet<PathBuf>) -> Result<(), String>;
}

/// The paths that the repository tracks, for example from Git.
pub trait Tracked: Sync {
    fn tracked(&self) -> Result<BTreeSet<PathBuf>, String>;
}

/// One run: the agent and its command.
pub struct Job<'a> {
    pub agent: &'a str,
    pub command: &'a Command,
}

/// The result of one run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunReport {
    /// `None` when `tx` failed before the command ended.
    pub outcome: Option<RunOutcome>,
    /// A failure of `tx`: before the command started, or in write-back.
    pub error: Option<String>,
    /// The tracked files that write-back staged.
    pub staged: BTreeSet<PathBuf>,
    /// The tracked files that write-back did not stage, and why.
    pub skipped: BTreeMap<PathBuf, SkipReason>,
}

impl RunReport {
    fn refused(message: String) -> Self {
        Self {
            error: Some(message),
            ..Self::default()
        }
    }

    pub fn exit_code(&self) -> i32 {
        exit_code(self.outcome, self.error.is_some())
    }

    /// The signal that stopped the command. The CLI sends it to itself.
    pub fn signal(&self) -> Option<i32> {
        match (self.outcome, &self.error) {
            (Some(RunOutcome::Signaled(signal)), None) => Some(signal),
            _ => None,
        }
    }
}

/// Where the lines of a staged file in the layer came from.
struct Origin {
    /// The buffer version that the lines were taken from.
    version: u64,
    /// The buffer line of each layer line, from 0. `None` is a line that
    /// the unwind of another agent put back.
    lines: Vec<Option<usize>>,
}

/// What the view of one agent shows for the files with its staged edits.
struct View {
    layer: Files,
    origins: BTreeMap<PathBuf, Origin>,
}

/// Run `job` in the view of its agent, then stage the changes of the
/// command. The lock of the agent holds from the start to the end, so a
/// second run of the same agent waits and sees the edits of the first.
pub fn run<F, S, H, T>(
    files: impl Fn() -> F,
    store: &mut S,
    host: &H,
    tracked: &T,
    job: &Job<'_>,
) -> RunReport
where
    F: FileStore,
    S: Store,
    H: ViewHost,
    T: Tracked,
{
    let guard = match host.lock(job.agent) {
        Ok(guard) => guard,
        Err(message) => return RunReport::refused(format!("cannot lock the view: {message}")),
    };
    let report = run_locked(&files, store, host, tracked, job);
    drop(guard);
    report
}

fn run_locked<F: FileStore, S: Store, H: ViewHost, T: Tracked>(
    files: &impl Fn() -> F,
    store: &mut S,
    host: &H,
    tracked: &T,
    job: &Job<'_>,
) -> RunReport {
    let view = match prepare(files, store, host, job.agent) {
        Ok(view) => view,
        Err(message) => return RunReport::refused(message),
    };
    let outcome = match host.run(job.agent, job.command) {
        Ok(outcome) => outcome,
        Err(message) => return RunReport::refused(format!("cannot run the command: {message}")),
    };
    let mut report = RunReport {
        outcome: Some(outcome),
        ..RunReport::default()
    };
    match write_back_changes(files, store, host, tracked, job, &view) {
        Ok((staged, skipped)) => {
            report.staged = staged;
            report.skipped = skipped;
        }
        Err(message) => report.error = Some(format!("write-back failed: {message}")),
    }
    report
}

/// Phase 1 and the first part of phase 2: compute the wanted layer in a
/// read transaction, then bring the layer of the host to it.
fn prepare<F: FileStore, S: Store, H: ViewHost>(
    files: &impl Fn() -> F,
    store: &mut S,
    host: &H,
    agent: &str,
) -> Result<View, String> {
    let view = transact(files(), store, None, false, |workspace| {
        Ok((build_view(workspace, agent)?, Vec::new()))
    })?;
    sync_layer(host, agent, &view.layer)
        .map_err(|message| format!("cannot sync the view: {message}"))?;
    Ok(view)
}

/// The files of the view of `agent`: each buffer with staged edits of the
/// agent, with only those edits. The edits of other agents leave it.
fn build_view<F: FileStore>(workspace: &Workspace<F>, agent: &str) -> Result<View, String> {
    let mut staged: BTreeMap<u64, &TxRecord> = BTreeMap::new();
    for record in &workspace.tx_log {
        if record.status == TxStatus::Staged {
            staged.insert(record.id, record);
        }
    }
    let mut paths: Vec<&PathBuf> = workspace.buffers.keys().collect();
    paths.sort();
    let mut view = View {
        layer: Files::new(),
        origins: BTreeMap::new(),
    };
    for rel in paths {
        let buffer = &workspace.buffers[rel];
        let mut ids = BTreeSet::new();
        let mut actors = BTreeSet::new();
        for delta in &buffer.history {
            if let Some(record) = staged.get(&delta.tx_id)
                && delta.version > buffer.base_version
            {
                ids.insert(record.id);
                actors.insert(record.actor.as_str());
            }
        }
        if !actors.contains(agent) {
            continue;
        }
        let unwound = workspace.unwound_lines(rel, buffer, &ids, |record| record.actor != agent);
        let Some(unwound) = unwound else {
            actors.remove(agent);
            let others: Vec<&str> = actors.into_iter().collect();
            return Err(format!(
                "the staged edits of {agent} in {} overlap staged edits by {}",
                rel.display(),
                others.join(", ")
            ));
        };
        let mut shown = buffer.clone();
        shown.lines = unwound.lines;
        view.layer.insert(rel.clone(), shown.to_bytes());
        view.origins.insert(
            rel.clone(),
            Origin {
                version: buffer.version,
                lines: unwound.origin,
            },
        );
    }
    Ok(view)
}

/// Bring the layer of the host to `wanted`. The manifest goes away before
/// the first op and comes back after the last one. A crash in between
/// leaves no manifest, so the next run starts from an empty layer. An old
/// manifest would say that a half-written layer is current.
fn sync_layer<H: ViewHost>(host: &H, agent: &str, wanted: &Files) -> Result<(), String> {
    let found = host.read_manifest(agent)?;
    let known = found.is_some();
    let last = if let Some(manifest) = found {
        manifest
    } else {
        host.reset_layer(agent)?;
        Manifest::default()
    };
    let plan = plan_layer(wanted, &last).map_err(|err| err.to_string())?;
    if known && plan.ops.is_empty() {
        return Ok(());
    }
    host.remove_manifest(agent)?;
    if !plan.ops.is_empty() {
        host.apply(agent, &plan.ops)?;
    }
    host.write_manifest(agent, &plan.manifest)
}

/// One tracked file that write-back stages.
struct Edit {
    /// The file as the view showed it. Empty when the view had no such file.
    old: Buffer,
    /// The file as the command left it.
    new: Buffer,
    text: String,
}

type Written = (BTreeSet<PathBuf>, BTreeMap<PathBuf, SkipReason>);

/// Phase 3: stage the tracked files that the command changed, as one
/// transaction of the agent. Only after the store commits, delete those files
/// from the write layer. A crash in between is safe: the next run sees
/// content equal to the view and only deletes it.
fn write_back_changes<F: FileStore, S: Store, H: ViewHost, T: Tracked>(
    files: &impl Fn() -> F,
    store: &mut S,
    host: &H,
    tracked: &T,
    job: &Job<'_>,
    view: &View,
) -> Result<Written, String> {
    let changes = host.changes(job.agent)?;
    if changes.is_empty() {
        return Ok(Written::default());
    }
    let tracked = tracked.tracked()?;
    let shown = shown_files(view, &files(), &changes, &tracked);
    let mut result =
        write_back(&changes, &tracked, &shown, is_loadable).map_err(|err| err.to_string())?;
    let edits = plan_edits(&shown, &mut result)?;
    if !edits.is_empty() {
        stage_edits(files, store, job, view, &edits)?;
    }
    host.clear(job.agent, &result.clear)?;
    let staged = result.stage.keys().cloned().collect();
    Ok((staged, result.skipped))
}

/// The content that the view showed for each changed tracked path: the layer
/// for a file with staged edits of the agent, else the file on disk.
fn shown_files(
    view: &View,
    disk: &impl FileStore,
    changes: &BTreeMap<PathBuf, Change>,
    tracked: &BTreeSet<PathBuf>,
) -> Files {
    let mut shown = Files::new();
    for rel in changes.keys() {
        // write_back refuses an unsafe path, so it must not reach the disk.
        if !tracked.contains(rel) || !is_safe_path(rel) {
            continue;
        }
        if let Some(content) = view.layer.get(rel) {
            shown.insert(rel.clone(), content.clone());
        } else if let Ok(content) = disk.read_bytes(rel) {
            shown.insert(rel.clone(), content);
        }
    }
    shown
}

/// Parse the files to stage. A staged edit holds lines, so it cannot change
/// the line ending style or the final newline of a file that has lines. Such
/// a file is skipped and stays in the write layer.
fn plan_edits(shown: &Files, result: &mut WriteBack) -> Result<BTreeMap<PathBuf, Edit>, String> {
    let mut edits = BTreeMap::new();
    let mut refused = Vec::new();
    for (rel, text) in &result.stage {
        let old = match shown.get(rel) {
            Some(content) => Buffer::from_bytes(rel.clone(), content)?,
            None => Buffer::new_file(rel.clone()),
        };
        let new = Buffer::from_bytes(rel.clone(), text.as_bytes())?;
        if old.lines.is_empty() || new.lines.is_empty() || same_format(&old, &new) {
            edits.insert(
                rel.clone(),
                Edit {
                    old,
                    new,
                    text: text.clone(),
                },
            );
        } else {
            refused.push(rel.clone());
        }
    }
    for rel in refused {
        result.stage.remove(&rel);
        result.clear.remove(&rel);
        result.skipped.insert(rel, SkipReason::NotText);
    }
    Ok(edits)
}

fn same_format(old: &Buffer, new: &Buffer) -> bool {
    (old.trailing_newline, old.crlf, old.bom) == (new.trailing_newline, new.crlf, new.bom)
}

/// Stage all edits as one transaction in one write transaction. A conflict
/// with an edit made since phase 1 fails the whole transaction.
fn stage_edits<F: FileStore, S: Store>(
    files: &impl Fn() -> F,
    store: &mut S,
    job: &Job<'_>,
    view: &View,
    edits: &BTreeMap<PathBuf, Edit>,
) -> Result<(), String> {
    let paths: Vec<PathBuf> = edits.keys().cloned().collect();
    transact(files(), store, Some(&paths), true, |workspace| {
        let events = stage_in(workspace, job, view, edits)?;
        Ok(((), events))
    })
}

fn stage_in<F: FileStore>(
    workspace: &mut Workspace<F>,
    job: &Job<'_>,
    view: &View,
    edits: &BTreeMap<PathBuf, Edit>,
) -> Result<Vec<Event>, String> {
    let mut ops = Vec::new();
    for (rel, edit) in edits {
        let buffer = workspace
            .ensure_loaded(rel)
            .map_err(|(_, message)| message.trim_end().to_string())?;
        let (version, origin) = match view.origins.get(rel) {
            Some(known) => (known.version, known.lines.clone()),
            None => (buffer.base_version, identity(edit.old.lines.len())),
        };
        ops.extend(file_ops(rel, version, &origin, edit)?);
    }
    if ops.is_empty() {
        return Ok(Vec::new());
    }
    let script = job.command.line();
    let staged = workspace
        .stage_tx(&ops, job.agent, "tx run write-back", &script)
        .map_err(|(response, _)| response.output.trim_end().to_string())?;
    Ok(workspace.finish_tx(staged, String::new()).1)
}

fn identity(count: usize) -> Vec<Option<usize>> {
    let mut lines = Vec::with_capacity(count);
    for index in 0..count {
        lines.push(Some(index));
    }
    lines
}

/// The edits of one file, from the bottom up. `origin` maps the old lines to
/// the buffer lines of `version`, and the rebase of the edit does the rest.
fn file_ops(
    rel: &Path,
    version: u64,
    origin: &[Option<usize>],
    edit: &Edit,
) -> Result<Vec<EditOp>, String> {
    if edit.new.lines.is_empty() {
        return Ok(Vec::new());
    }
    if edit.old.lines.is_empty() {
        // The text sets the line ending style of a file that had no lines.
        return Ok(vec![EditOp::Insert {
            rel: rel.to_path_buf(),
            version,
            anchor: 1,
            after: false,
            text: edit.text.clone(),
        }]);
    }
    let mut ops = Vec::new();
    for hunk in line_hunks(&edit.old.lines, &edit.new.lines).iter().rev() {
        ops.push(hunk_op(rel, version, origin, hunk)?);
    }
    Ok(ops)
}

fn hunk_op(
    rel: &Path,
    version: u64,
    origin: &[Option<usize>],
    hunk: &Hunk,
) -> Result<EditOp, String> {
    let beside = || {
        format!(
            "{} changed next to an edit by another agent; nothing is staged",
            rel.display()
        )
    };
    if hunk.old_len == 0 {
        let (anchor, after) = insert_site(origin, hunk.old_start).ok_or_else(beside)?;
        let mut text = hunk.new_lines.join("\n");
        text.push('\n');
        return Ok(EditOp::Insert {
            rel: rel.to_path_buf(),
            version,
            anchor,
            after,
            text,
        });
    }
    let (start, end) =
        buffer_span(&origin[hunk.old_start..hunk.old_start + hunk.old_len]).ok_or_else(beside)?;
    Ok(EditOp::Splice {
        rel: rel.to_path_buf(),
        version,
        start,
        end,
        lines: hunk.new_lines.clone(),
    })
}

/// The buffer lines, from 1, of lines that come from one unbroken span.
fn buffer_span(origin: &[Option<usize>]) -> Option<(usize, usize)> {
    let first = origin.first().copied()??;
    let mut last = first;
    for item in &origin[1..] {
        let index = (*item)?;
        if index != last + 1 {
            return None;
        }
        last = index;
    }
    Some((first + 1, last + 1))
}

/// The buffer line, from 1, to insert before or after. It is the line that
/// follows the gap, or else the line that precedes it.
fn insert_site(origin: &[Option<usize>], at: usize) -> Option<(usize, bool)> {
    if let Some(Some(index)) = origin.get(at) {
        return Some((index + 1, false));
    }
    let before = at.checked_sub(1)?;
    let index = origin.get(before).copied()??;
    Some((index + 1, true))
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
