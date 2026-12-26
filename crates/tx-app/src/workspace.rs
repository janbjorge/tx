use crate::pending::{filter_diff_for_path, selected};
use crate::store::{FileStore, WriteAllError, resolve_user_path, write_refusal};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tx_domain::block::{BlockKind, OutlineEntry, outline_block, outline_entries, select_block};
use tx_domain::buffer::{Buffer, FileStyle, diff_deadline, sha256_hex};
use tx_domain::protocol::{Event, Response, TxSummary, WorkspaceView};
use tx_domain::time::utc_text;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TxStatus {
    Staged,
    Committed,
    Reverted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InverseSplice {
    pub path: PathBuf,
    pub start: usize,
    pub inserted_len: usize,
    pub removed_lines: Vec<String>,
    /// The style of the file before a call that changed the whole file.
    pub style: Option<FileStyle>,
}

#[derive(Debug, Clone)]
pub struct TxRecord {
    pub id: u64,
    pub actor: String,
    pub intent: String,
    pub script: String,
    pub status: TxStatus,
    pub files: Vec<PathBuf>,
    pub added: usize,
    pub removed: usize,
    /// Unix ms when the store saved the tx as staged; 0 when unknown.
    pub staged_at_ms: u64,
    /// Unix ms when the tx was committed or reverted; 0 while staged or unknown.
    pub done_at_ms: u64,
    pub diff: String,
    pub inverse_ops: Vec<InverseSplice>,
}

/// Newest finished txs that the log keeps; older ones leave memory and SQLite.
pub const FINISHED_TX_LIMIT: usize = 1000;

#[derive(Debug, Clone)]
pub struct WorkspaceSnapshot {
    pub next_tx_id: u64,
    pub state_seq: u64,
    pub buffers: Vec<Buffer>,
    pub tx_log: Vec<TxRecord>,
    /// The version at which each actor last read each file, and the disk hash
    /// of the text it showed.
    pub reads: Vec<(String, PathBuf, u64, String)>,
}

impl TxRecord {
    pub fn summary(&self) -> TxSummary {
        TxSummary {
            id: self.id,
            actor: self.actor.clone(),
            intent: self.intent.clone(),
            script: self.script.clone(),
            status: match self.status {
                TxStatus::Staged => "staged".into(),
                TxStatus::Committed => "committed".into(),
                TxStatus::Reverted => "reverted".into(),
            },
            files: self
                .files
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            added: self.added,
            removed: self.removed,
            staged_at_ms: self.staged_at_ms,
            done_at_ms: self.done_at_ms,
            diff: self.diff.clone(),
        }
    }
}

pub(crate) struct Workspace<S: FileStore> {
    pub(crate) store: S,
    pub buffers: HashMap<PathBuf, Buffer>,
    pub tx_log: Vec<TxRecord>,
    pub(crate) next_tx_id: u64,
    state_seq: u64,
    /// The version of each file that each actor last read with `peek` or
    /// `find`, and the disk hash of the text it showed, keyed by actor and
    /// path.
    pub(crate) reads: HashMap<(String, PathBuf), (u64, String)>,
    /// The number of stored buffer rows, when a request loaded only some.
    pub(crate) open_rows: Option<usize>,
}

impl<S: FileStore> Workspace<S> {
    pub(crate) fn new(store: S) -> Self {
        Self {
            store,
            buffers: HashMap::new(),
            tx_log: Vec::new(),
            next_tx_id: 1,
            state_seq: 0,
            reads: HashMap::new(),
            open_rows: None,
        }
    }

    pub(crate) fn into_store(self) -> S {
        self.store
    }

    pub(crate) fn next_tx_id(&self) -> u64 {
        self.next_tx_id
    }

    pub(crate) fn state_seq(&self) -> u64 {
        self.state_seq
    }

    pub(crate) fn record_events(&mut self, events: &[Event]) {
        let count = u64::try_from(events.len()).unwrap_or(u64::MAX);
        self.state_seq = self.state_seq.saturating_add(count);
    }

    pub(crate) fn restore_snapshot(&mut self, snapshot: WorkspaceSnapshot) {
        self.next_tx_id = snapshot.next_tx_id.max(1);
        self.state_seq = snapshot.state_seq;
        self.buffers.clear();
        for buf in snapshot.buffers {
            self.buffers.insert(buf.rel_path.clone(), buf);
        }
        self.tx_log = snapshot.tx_log;
        self.reads.clear();
        for (actor, rel, version, disk_hash) in snapshot.reads {
            self.reads.insert((actor, rel), (version, disk_hash));
        }
    }

    pub(crate) fn ensure_loaded(&mut self, rel: &Path) -> Result<&mut Buffer, (i32, String)> {
        if let Some(reason) = self.deleted_reason(rel) {
            return Err((3, format!("{reason}\n")));
        }
        if self.buffers.contains_key(rel) {
            match read_loadable(&self.store, rel) {
                Ok(bytes) => {
                    let current_hash = sha256_hex(&bytes);
                    let buf = self.buffers.get_mut(rel).expect("checked contains_key");
                    if current_hash != buf.disk_hash {
                        if buf.is_dirty() {
                            return Err((
                                4,
                                format!(
                                    "STALE {} (modified externally on disk; run `tx reload {}`)\n",
                                    rel.display(),
                                    rel.display()
                                ),
                            ));
                        }
                        let reloaded =
                            reloaded_buffer(rel, &bytes, Some(&*buf)).map_err(|err| (3, err))?;
                        *buf = reloaded;
                    }
                }
                Err(err) => {
                    let buf = self.buffers.get(rel).expect("checked contains_key");
                    // A staged `create` is not on disk until its commit.
                    if buf.is_new() && buf.is_dirty() {
                        return Ok(self.buffers.get_mut(rel).expect("checked contains_key"));
                    }
                    if buf.is_dirty() {
                        return Err((
                            4,
                            format!(
                                "STALE {} (deleted or unreadable on disk; run `tx reload {}`)\n",
                                rel.display(),
                                rel.display()
                            ),
                        ));
                    }
                    return Err((3, format!("{err}\n")));
                }
            }
            return Ok(self.buffers.get_mut(rel).expect("checked contains_key"));
        }

        let bytes = read_loadable(&self.store, rel).map_err(|err| (3, format!("{err}\n")))?;
        let mut buf = Buffer::from_bytes(rel.to_path_buf(), &bytes).map_err(|err| (3, err))?;
        self.jump_past_stale_reads(&mut buf);
        self.buffers.insert(rel.to_path_buf(), buf);
        Ok(self.buffers.get_mut(rel).expect("just inserted"))
    }

    /// Why no request can read or edit `rel`, when a staged tx deletes it.
    pub(crate) fn deleted_reason(&self, rel: &Path) -> Option<String> {
        let buf = self.buffers.get(rel).filter(|buf| buf.deleted)?;
        let delta = buf.history.last()?;
        Some(format!(
            "{} is deleted in staged tx#{} by {}",
            rel.display(),
            delta.tx_id,
            delta.actor
        ))
    }

    /// A file with no stored buffer loads as v1. A saved read of other disk
    /// text, or of a later version, names lines that are gone, so the buffer
    /// jumps past it, as a reload does. Then a client that holds that version
    /// gets `STALE` and reads the file again.
    pub(crate) fn jump_past_stale_reads(&self, buf: &mut Buffer) {
        let mut newest = None;
        for ((_, rel), (version, disk_hash)) in &self.reads {
            let other_text = !disk_hash.is_empty() && *disk_hash != buf.disk_hash;
            if *rel == buf.rel_path && (other_text || *version > buf.version) {
                newest = newest.max(Some(*version));
            }
        }
        if let Some(version) = newest {
            buf.version = version.saturating_add(2);
            buf.base_version = buf.version;
        }
    }

    /// Note that `actor` read the `shown` line ranges of `rel` at `version`.
    /// A span checks the edits of other actors from the
    /// read version on. A read moves that version only when it showed every
    /// line that other actors changed since then: it never vouches for
    /// lines it did not show.
    pub(crate) fn note_read(
        &mut self,
        actor: &str,
        rel: &Path,
        version: u64,
        shown: &[(usize, usize)],
    ) {
        if let Some(buf) = self.buffers.get(rel) {
            // A commit pruned or a reload cleared the history before its
            // oldest entry, so only the edits it still holds can be checked.
            let oldest = buf
                .history
                .first()
                .map_or(buf.version, |delta| delta.version);
            let read = self.last_read(actor, rel).unwrap_or(buf.base_version);
            let seen = read.max(oldest.saturating_sub(1));
            if !shows_changes_since(buf, seen, shown, actor) {
                return;
            }
        }
        let disk_hash = self
            .buffers
            .get(rel)
            .map_or_else(String::new, |buf| buf.disk_hash.clone());
        self.reads
            .insert((actor.to_string(), rel.to_path_buf()), (version, disk_hash));
    }

    /// Each (actor, file, version, disk hash) read, sorted.
    pub(crate) fn read_entries(&self) -> Vec<(String, PathBuf, u64, String)> {
        let mut entries = Vec::with_capacity(self.reads.len());
        for ((actor, rel), (version, disk_hash)) in &self.reads {
            entries.push((actor.clone(), rel.clone(), *version, disk_hash.clone()));
        }
        entries.sort();
        entries
    }

    /// The version at which `actor` last read `rel`, if it read it.
    pub(crate) fn last_read(&self, actor: &str, rel: &Path) -> Option<u64> {
        self.reads
            .get(&(actor.to_string(), rel.to_path_buf()))
            .map(|(version, _)| *version)
    }

    /// The transaction with id `tx_id`, found by binary search. The log stays
    /// sorted by id, because ids increase as transactions are staged.
    pub(crate) fn tx_record(&self, tx_id: u64) -> Option<&TxRecord> {
        let index = self
            .tx_log
            .binary_search_by_key(&tx_id, |rec| rec.id)
            .ok()?;
        self.tx_log.get(index)
    }

    pub(crate) fn peek(
        &mut self,
        path: &str,
        start: Option<usize>,
        end: Option<usize>,
        block: Option<String>,
        actor: &str,
    ) -> (Response, Vec<Event>) {
        let rel = match resolve_user_path(&self.store, path) {
            Ok(resolved) => resolved,
            Err(resp) => return (resp, vec![]),
        };
        let buf = match self.ensure_loaded(&rel) {
            Ok(loaded) => loaded,
            Err((code, msg)) => return (Response::err(code, msg), vec![]),
        };

        let (view_start, view_end) = if let Some(spec) = block {
            let (kind, line) = match BlockKind::parse_spec(&spec) {
                Ok(parsed) => parsed,
                Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
            };
            match select_block(&buf.lines, line, kind) {
                Ok(range) => range,
                Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
            }
        } else {
            match validate_peek_range(buf.lines.len(), start, end) {
                Ok(range) => range,
                Err(msg) => return (Response::err(3, msg), vec![]),
            }
        };

        let view = buf.viewport(view_start, view_end, 0);
        let version = buf.version;
        self.note_read(actor, &rel, version, &[(view_start, view_end)]);
        let events = vec![Event::Focus {
            actor: actor.to_string(),
            path: rel.display().to_string(),
            start: view_start,
            end: view_end,
            action: "peek".into(),
            version: Some(version),
        }];
        self.record_events(&events);
        (Response::ok(view), events)
    }

    /// Show the outline of `path` as closed vim indent folds. With a `line`,
    /// open the fold at that line instead, like vim `zo`.
    pub(crate) fn outline(
        &mut self,
        path: &str,
        line: Option<usize>,
        actor: &str,
    ) -> (Response, Vec<Event>) {
        let rel = match resolve_user_path(&self.store, path) {
            Ok(resolved) => resolved,
            Err(resp) => return (resp, vec![]),
        };
        let buf = match self.ensure_loaded(&rel) {
            Ok(loaded) => loaded,
            Err((code, msg)) => return (Response::err(code, msg), vec![]),
        };
        let view = match outline_view(buf, line) {
            Ok(view) => view,
            Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
        };
        let version = buf.version;
        self.note_read(actor, &rel, version, &view.shown);
        let events = vec![Event::Focus {
            actor: actor.to_string(),
            path: rel.display().to_string(),
            start: view.start,
            end: view.end.max(view.start),
            action: "outline".into(),
            version: Some(version),
        }];
        self.record_events(&events);
        (Response::ok(view.text), events)
    }

    /// Show lines `start..end`, or their folds, to a person who follows an
    /// agent. It takes `&self`: a look must not count as a read.
    // shortcut: folds from line 1 show the whole file, also when the agent
    // opened the fold at line 1; store the line in the event if that matters.
    pub(crate) fn show(&self, path: &str, start: usize, end: usize, folds: bool) -> Response {
        let rel = match resolve_user_path(&self.store, path) {
            Ok(resolved) => resolved,
            Err(resp) => return resp,
        };
        let buf = match self.current_buffer(&rel) {
            Ok(current) => current,
            Err(err) => return Response::err(3, format!("{err}\n")),
        };
        let text = if folds {
            match outline_view(&buf, (start > 1).then_some(start)) {
                Ok(view) => view.text,
                Err(err) => return Response::err(3, format!("{err}\n")),
            }
        } else {
            buf.viewport(start, end, 0)
        };
        Response::ok_with_data(text, serde_json::json!({ "version": buf.version }))
    }

    /// The buffer that the next read of `rel` gets, without loading it into
    /// the workspace. Staged text wins over a disk change.
    fn current_buffer(&self, rel: &Path) -> Result<Buffer, String> {
        if let Some(reason) = self.deleted_reason(rel) {
            return Err(reason);
        }
        let held = self.buffers.get(rel);
        if let Some(buf) = held
            && buf.is_dirty()
        {
            return Ok(buf.clone());
        }
        let mut fresh = self.reload_buffer(rel)?;
        match held {
            Some(buf) if buf.disk_hash == fresh.disk_hash => return Ok(buf.clone()),
            Some(_) => {}
            None => self.jump_past_stale_reads(&mut fresh),
        }
        Ok(fresh)
    }

    /// The places in the log of the staged `tx_ids`, or of the latest staged
    /// transaction of `actor` when there is no id.
    fn undo_targets(
        &self,
        tx_ids: impl IntoIterator<Item = u64>,
        actor: &str,
    ) -> Result<BTreeSet<usize>, Response> {
        let mut targets = BTreeSet::new();
        for id in tx_ids {
            let staged = |tx: &TxRecord| tx.id == id && tx.status == TxStatus::Staged;
            let Some(idx) = self.tx_log.iter().position(staged) else {
                let reason = format!("no staged transaction tx#{id} to undo\n");
                return Err(Response::err(3, reason));
            };
            targets.insert(idx);
        }
        if !targets.is_empty() {
            return Ok(targets);
        }
        let own = |tx: &TxRecord| tx.status == TxStatus::Staged && tx.actor == actor;
        if let Some(idx) = self.tx_log.iter().rposition(own) {
            return Ok(BTreeSet::from([idx]));
        }
        let any_staged = self.tx_log.iter().any(|tx| tx.status == TxStatus::Staged);
        let reason = if any_staged {
            format!(
                "no staged transaction by {actor} to undo; pass an id to undo one of another actor\n"
            )
        } else {
            "no staged transaction to undo\n".to_string()
        };
        Err(Response::err(3, reason))
    }

    /// Whether the transaction at `idx` can be undone after every newer one
    /// of `targets`.
    fn check_undo_safe(&self, idx: usize, targets: &BTreeSet<usize>) -> Result<(), Response> {
        let target = &self.tx_log[idx];
        // The inverse splices hold line numbers from right after the edit, so a
        // later edit of the same file makes them wrong.
        for (at, newer) in self.tx_log.iter().enumerate().skip(idx + 1) {
            if targets.contains(&at) {
                continue;
            }
            let status = match newer.status {
                TxStatus::Committed => "committed",
                TxStatus::Staged => "staged",
                TxStatus::Reverted => continue,
            };
            for file in &target.files {
                if newer.files.contains(file) {
                    return Err(Response::err(
                        3,
                        format!(
                            "cannot undo tx#{}: newer {status} tx#{} by {} modified {}\n",
                            target.id,
                            newer.id,
                            newer.actor,
                            file.display()
                        ),
                    ));
                }
            }
        }
        for file in &target.files {
            if self.buffers.contains_key(file) && !self.has_pending_delta(target, file) {
                return Err(Response::err(
                    3,
                    format!(
                        "cannot undo tx#{}: {} is already on disk\n",
                        target.id,
                        file.display()
                    ),
                ));
            }
        }
        // A clean committed file can be reloaded via `ensure_loaded`, clearing
        // buffer history and invalidating stored inverse splice coordinates.
        for inv in &target.inverse_ops {
            let has_delta = self
                .buffers
                .get(&inv.path)
                .is_some_and(|buf| buf.has_delta_for(target.id));
            if !has_delta {
                return Err(Response::err(
                    3,
                    format!(
                        "cannot undo tx#{}: {} was reloaded from disk after tx#{}\n",
                        target.id,
                        inv.path.display(),
                        target.id
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Undo every transaction of `tx_ids`, newest first, or none of them.
    pub(crate) fn undo(
        &mut self,
        tx_ids: impl IntoIterator<Item = u64>,
        actor: &str,
    ) -> (Response, Vec<Event>) {
        let targets = match self.undo_targets(tx_ids, actor) {
            Ok(targets) => targets,
            Err(resp) => return (resp, vec![]),
        };
        for &idx in &targets {
            if let Err(resp) = self.check_undo_safe(idx, &targets) {
                return (resp, vec![]);
            }
        }

        let mut out = String::new();
        let mut events = Vec::new();
        for idx in targets.into_iter().rev() {
            let tx_id = self.revert_tx(idx, actor);
            let _ = writeln!(out, "UNDONE tx#{tx_id}");
            events.push(Event::TxReverted {
                tx_id,
                actor: actor.to_string(),
            });
        }
        self.drop_old_finished_txs();
        self.record_events(&events);
        (Response::ok(out), events)
    }

    /// Put back the lines from before the transaction at `idx`. Return its id.
    fn revert_tx(&mut self, idx: usize, actor: &str) -> u64 {
        let target_id = self.tx_log[idx].id;
        let inverses = self.tx_log[idx].inverse_ops.clone();
        for inv in inverses.into_iter().rev() {
            if let Some(buf) = self.buffers.get_mut(&inv.path) {
                buf.undo_splice(
                    inv.start,
                    inv.inserted_len,
                    inv.removed_lines,
                    actor,
                    target_id,
                );
                if let Some(style) = inv.style {
                    buf.set_style(style);
                }
            }
        }
        self.tx_log[idx].status = TxStatus::Reverted;
        target_id
    }

    pub(crate) fn status(&self, json: bool) -> Response {
        let open = self.open_rows.unwrap_or(self.buffers.len());
        let mut dirty_files = BTreeMap::new();
        let mut deleted = BTreeSet::new();
        for (path, buf) in &self.buffers {
            if buf.is_dirty() {
                dirty_files.insert(path.display().to_string(), buf.version);
            }
            if buf.deleted {
                deleted.insert(path.display().to_string());
            }
        }
        let staged_count = self
            .tx_log
            .iter()
            .filter(|tx| tx.status == TxStatus::Staged)
            .count();

        let payload = serde_json::json!({
            "root": self.store.root_display(),
            "open_buffers": open,
            "dirty_files": dirty_files,
            "staged_tx_count": staged_count,
            "total_tx_count": self.tx_log.len(),
        });

        if json {
            return json_response(payload);
        }

        let mut out = format!(
            "root: {}  open: {}  dirty: {}  staged_tx: {staged_count}\n",
            self.store.root_display(),
            open,
            dirty_files.len()
        );
        for (path, ver) in &dirty_files {
            let mark = if deleted.contains(path) { 'D' } else { 'M' };
            let _ = writeln!(out, "  {mark} {path}@v{ver}");
        }
        Response::ok_with_data(out, payload)
    }

    /// Resolve the paths that narrow a `log` or a `diff`.
    fn resolve_targets<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<PathBuf>, Response> {
        let mut targets = Vec::new();
        for path in paths {
            match self.store.resolve_rel_path(path) {
                Ok(rel) => targets.push(rel),
                Err(err) => return Err(Response::err(3, format!("{err}\n"))),
            }
        }
        Ok(targets)
    }

    pub(crate) fn log<'a>(
        &self,
        limit: usize,
        json: bool,
        by: Option<&str>,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Response {
        let targets = match self.resolve_targets(paths) {
            Ok(targets) => targets,
            Err(resp) => return resp,
        };
        let items: Vec<TxSummary> = self
            .tx_log
            .iter()
            .rev()
            .filter(|tx| by.is_none_or(|actor| tx.actor == actor))
            .filter(|tx| targets.is_empty() || tx.files.iter().any(|file| selected(&targets, file)))
            .take(limit)
            .map(TxRecord::summary)
            .collect();
        let payload = serde_json::to_value(&items).unwrap_or(serde_json::Value::Null);
        if json {
            return json_response(payload);
        }
        if items.is_empty() {
            return Response::ok_with_data("no transactions\n", payload);
        }
        let mut out = String::new();
        for item in &items {
            let _ = writeln!(
                out,
                "#{} [{}] {} {} (+{} -{}) {} - {}",
                item.id,
                item.status,
                utc_text(item.staged_at_ms),
                item.actor,
                item.added,
                item.removed,
                item.files.join(","),
                item.intent
            );
        }
        Response::ok_with_data(out, payload)
    }

    pub(crate) fn agents(&self, json: bool) -> Response {
        let mut stats: BTreeMap<String, AgentStats> = BTreeMap::new();
        for tx in &self.tx_log {
            if tx.status == TxStatus::Reverted {
                continue;
            }
            let entry = stats.entry(tx.actor.clone()).or_default();
            entry.tx_count += 1;
            if tx.status == TxStatus::Staged {
                entry.staged_count += 1;
            }
            entry.added += tx.added;
            entry.removed += tx.removed;
            for file in &tx.files {
                entry.files.insert(file.display().to_string());
            }
            for at in [tx.staged_at_ms, tx.done_at_ms] {
                if at == 0 {
                    continue;
                }
                if entry.first_at_ms == 0 || at < entry.first_at_ms {
                    entry.first_at_ms = at;
                }
                entry.last_at_ms = entry.last_at_ms.max(at);
            }
        }

        let payload = serde_json::to_value(&stats).unwrap_or(serde_json::Value::Null);
        if json {
            return json_response(payload);
        }
        if stats.is_empty() {
            return Response::ok_with_data("no agents recorded\n", payload);
        }
        let mut out = String::new();
        for (actor, info) in &stats {
            let files: Vec<&str> = info.files.iter().map(String::as_str).collect();
            let _ = writeln!(
                out,
                "{actor}  tx:{} (staged:{})  +{} -{}  last: {}  files: {}",
                info.tx_count,
                info.staged_count,
                info.added,
                info.removed,
                utc_text(info.last_at_ms),
                files.join(",")
            );
        }
        Response::ok_with_data(out, payload)
    }

    pub(crate) fn diff<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
        tx_id: Option<u64>,
        by: Option<&str>,
    ) -> Response {
        let deadline = diff_deadline();
        let targets = match self.resolve_targets(paths) {
            Ok(targets) => targets,
            Err(resp) => return resp,
        };
        if let Some(id) = tx_id {
            let Some(tx) = self.tx_record(id) else {
                return Response::err(3, format!("tx#{id} not found\n"));
            };
            if targets.is_empty() {
                return Response::ok(tx.diff.clone());
            }
            let mut out = String::new();
            for file in tx.files.iter().filter(|file| selected(&targets, file)) {
                out.push_str(&filter_diff_for_path(&tx.diff, file));
            }
            return Response::ok(out);
        }
        if let Some(actor) = by {
            let mut out = String::new();
            for tx in &self.tx_log {
                if tx.status != TxStatus::Staged || tx.actor != actor {
                    continue;
                }
                let pending = self.pending_diff(tx, &targets);
                if !pending.is_empty() {
                    let _ = writeln!(out, "# tx#{} {} - {}", tx.id, tx.actor, tx.intent);
                    out.push_str(&pending);
                }
            }
            return Response::ok(out);
        }
        let mut named: Vec<&PathBuf> = self.buffers.keys().collect();
        named.retain(|rel| selected(&targets, rel));
        named.sort();
        let mut out = String::new();
        for buf_path in named {
            out.push_str(&self.buffers[buf_path].full_unified_diff(deadline));
        }
        Response::ok(out)
    }

    pub(crate) fn snapshot_view(&self, limit: usize, by: Option<&str>) -> WorkspaceView {
        let txs = self
            .tx_log
            .iter()
            .rev()
            .filter(|tx| by.is_none_or(|actor| tx.actor == actor))
            .take(limit)
            .map(TxRecord::summary)
            .collect();
        WorkspaceView {
            state_seq: self.state_seq,
            txs,
        }
    }

    /// The files that a bare commit of `actor` takes.
    pub(crate) fn staged_files(&self, actor: &str) -> Response {
        let mut files: Vec<String> = Vec::new();
        for rel in self.dirty_targets(Some(actor)) {
            files.push(rel.display().to_string());
        }
        files.sort();
        Response::ok_with_data("", serde_json::json!(files))
    }

    fn check_targets_fresh(&self, targets: &[PathBuf]) -> Result<(), Response> {
        for rel in targets {
            let Some(buf) = self.buffers.get(rel) else {
                continue;
            };
            if !buf.is_dirty() {
                continue;
            }
            match self.store.read_bytes_capped(rel, MAX_LOAD_BYTES, 0) {
                Ok(Some(disk_bytes)) => {
                    if sha256_hex(&disk_bytes) != buf.disk_hash {
                        return Err(Response::err(
                            4,
                            format!(
                                "STALE {} (modified externally on disk; run `tx reload {}`)\n",
                                rel.display(),
                                rel.display()
                            ),
                        ));
                    }
                }
                // A file now past the load limit cannot match the staged hash.
                Ok(None) => {
                    return Err(Response::err(
                        4,
                        format!(
                            "STALE {} (modified externally on disk; run `tx reload {}`)\n",
                            rel.display(),
                            rel.display()
                        ),
                    ));
                }
                Err(_) if buf.is_new() => {}
                // The file is gone already, as the commit wants it.
                Err(_) if buf.deleted && !self.store.exists(rel) => {}
                Err(_) => {
                    return Err(Response::err(
                        4,
                        format!(
                            "STALE {} (deleted or unreadable on disk; run `tx reload {}`)\n",
                            rel.display(),
                            rel.display()
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Resolve each dirty target again. A symlink swapped in after staging must not
    /// move the write outside the root, so one bad target refuses the whole commit.
    fn check_targets_contained(&self, targets: &[PathBuf]) -> Result<(), Response> {
        for rel in targets {
            let Some(buf) = self.buffers.get(rel) else {
                continue;
            };
            if !buf.is_dirty() {
                continue;
            }
            let raw = rel.to_string_lossy();
            // The state can come from somewhere else than `exec`, so check again.
            if let Some(refusal) = write_refusal(rel, &raw) {
                return Err(Response::err(3, format!("{refusal}; nothing written\n")));
            }
            match self.store.resolve_rel_path(&raw) {
                Ok(resolved) if resolved == *rel => {}
                Ok(resolved) => {
                    return Err(Response::err(
                        3,
                        format!(
                            "path {} now resolves to {}; nothing written\n",
                            rel.display(),
                            resolved.display()
                        ),
                    ));
                }
                Err(err) => return Err(Response::err(3, format!("{err}; nothing written\n"))),
            }
        }
        Ok(())
    }

    /// Removing the old file of a rename while its new path stays staged
    /// would leave the only copy in the state, and a reload drops that copy.
    /// A path that is clean in between was renamed again, so follow it.
    fn check_renames_whole(&self, targets: &[PathBuf]) -> Result<(), Response> {
        let mut moved: BTreeSet<&PathBuf> = targets
            .iter()
            .filter(|rel| self.buffers.get(*rel).is_some_and(|buf| buf.deleted))
            .collect();
        for tx in &self.tx_log {
            let Some(old) = tx.files.iter().find(|file| moved.contains(file)) else {
                continue;
            };
            if tx.status != TxStatus::Staged {
                continue;
            }
            for file in &tx.files {
                match self.buffers.get(file) {
                    Some(buf) if buf.is_dirty() => {
                        if buf.mode.is_some() && !targets.contains(file) {
                            return Err(Response::err(
                                3,
                                format!(
                                    "{} is renamed to {}, which this commit leaves out; name both paths; nothing written\n",
                                    old.display(),
                                    file.display()
                                ),
                            ));
                        }
                    }
                    _ => {
                        moved.insert(file);
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn staged_txs_on<'a>(
        &'a self,
        rel: &'a PathBuf,
    ) -> impl Iterator<Item = &'a TxRecord> {
        self.tx_log
            .iter()
            // A file that a partial commit wrote holds no edits of the tx.
            .filter(move |tx| {
                tx.status == TxStatus::Staged
                    && tx.files.contains(rel)
                    && self.has_pending_delta(tx, rel)
            })
    }

    /// One line for each file of `targets` with staged edits of an actor
    /// other than `actor`.
    pub(crate) fn foreign_edits<'a>(
        &self,
        targets: impl IntoIterator<Item = &'a PathBuf>,
        actor: &str,
    ) -> String {
        let mut out = String::new();
        for rel in targets {
            if !self.buffers.get(rel).is_some_and(Buffer::is_dirty) {
                continue;
            }
            let others: Vec<String> = self
                .staged_txs_on(rel)
                .filter(|tx| tx.actor != actor)
                .map(|tx| format!("tx#{} by {}", tx.id, tx.actor))
                .collect();
            if !others.is_empty() {
                let _ = writeln!(
                    out,
                    "{} has staged edits from {}",
                    rel.display(),
                    others.join(", ")
                );
            }
        }
        out
    }

    /// A commit writes whole files, so writing a file that holds another
    /// actor's staged edits would write their unfinished work too.
    fn check_no_foreign_edits(&self, targets: &[PathBuf], actor: &str) -> Result<(), Response> {
        let mut out = self.foreign_edits(targets, actor);
        if out.is_empty() {
            return Ok(());
        }
        out.push_str(
            "nothing written; to write their edits too, run `tx commit --all <path>`, or let them commit first\n",
        );
        Err(Response::err(3, out))
    }

    fn resolve_commit_targets(
        &self,
        paths: &[String],
        own: Option<&str>,
    ) -> Result<Vec<PathBuf>, Response> {
        let mut targets = self.dirty_targets(own);
        if !paths.is_empty() {
            // Two spellings of one path must not write the file twice.
            let mut named = BTreeSet::new();
            for path in paths {
                named.insert(resolve_user_path(&self.store, path)?);
            }
            // A directory takes the files that a bare commit takes below it.
            targets.retain(|rel| rel.ancestors().any(|above| named.contains(above)));
            named.extend(targets);
            targets = named.into_iter().collect();
        }
        if let Some(actor) = own {
            self.check_no_foreign_edits(&targets, actor)?;
        }
        Ok(targets)
    }

    fn finalize_written_commit(
        &mut self,
        actor: &str,
        written: Vec<String>,
    ) -> (Vec<u64>, Vec<Event>) {
        let committed_tx_ids = self.mark_committed_transactions();
        self.drop_old_finished_txs();
        let events = vec![Event::Committed {
            files: written,
            tx_ids: committed_tx_ids.clone(),
            actor: actor.to_string(),
        }];
        self.record_events(&events);
        (committed_tx_ids, events)
    }

    /// Keep the newest finished txs so the log and its database rows stay bounded.
    fn drop_old_finished_txs(&mut self) {
        let finished = self
            .tx_log
            .iter()
            .filter(|tx| tx.status != TxStatus::Staged);
        let mut surplus = finished.count().saturating_sub(FINISHED_TX_LIMIT);
        self.tx_log.retain(|tx| {
            let drop = surplus > 0 && tx.status != TxStatus::Staged;
            surplus -= usize::from(drop);
            !drop
        });
    }

    fn dirty_changes(&self, targets: Vec<PathBuf>) -> Changes {
        let mut changes = Changes::default();
        for rel in targets {
            let Some(buf) = self.buffers.get(&rel) else {
                continue;
            };
            if buf.deleted {
                changes.removed.push(rel);
            } else if buf.is_dirty() {
                if let Some(mode) = buf.mode {
                    changes.modes.insert(rel.clone(), mode);
                }
                changes.files.push((rel, buf.to_bytes()));
            }
        }
        changes
    }

    /// Write the files, then remove the deleted ones. A failure between the
    /// two leaves a file too many and loses no text.
    fn write_changes(&self, changes: &Changes) -> Result<(), WriteAllError> {
        self.store
            .write_all_atomic(&changes.files, &changes.modes)?;
        let mut written: Vec<PathBuf> = changes.files.iter().map(|(rel, _)| rel.clone()).collect();
        for rel in &changes.removed {
            if let Err(message) = self.store.remove(rel) {
                return Err(WriteAllError { message, written });
            }
            written.push(rel.clone());
        }
        Ok(())
    }

    /// Make the buffer of `rel` clean after its lines reached the disk. An
    /// empty `disk_hash` means that the commit removed the file.
    fn settle_buffer(
        &mut self,
        rel: &Path,
        disk_hash: String,
        deadline: Option<Instant>,
    ) -> Option<CommittedFileStat> {
        let buf = self.buffers.get_mut(rel)?;
        let (added, removed) = buf.diff_line_counts(deadline);
        buf.disk_hash = disk_hash;
        buf.deleted = false;
        buf.mode = None;
        buf.base_lines = std::sync::Arc::new(buf.lines.clone());
        buf.base_version = buf.version;
        buf.prune_history();
        // The written bytes of an empty file hold no BOM, as a fresh load would see.
        buf.bom &= !buf.lines.is_empty();
        Some(CommittedFileStat {
            path: rel.display().to_string(),
            lines_added: added,
            lines_removed: removed,
        })
    }

    /// The dirty buffers, or with `own` only those that hold a staged tx
    /// of that actor. Other actors' edits in the same buffer do not matter.
    fn dirty_targets(&self, own: Option<&str>) -> Vec<PathBuf> {
        self.buffers
            .iter()
            .filter(|(path, buf)| {
                buf.is_dirty()
                    && own.is_none_or(|actor| self.staged_txs_on(path).any(|tx| tx.actor == actor))
            })
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The files that `tx run` shows to `actor` over the disk: the full
    /// content of each dirty buffer that holds a staged tx of the actor.
    /// It is the filter of a bare `commit` without the foreign-edit
    /// refusal, so a shared buffer shows its whole content. A stale file is
    /// refused, because a test of it says nothing about the disk. Reads only.
    pub(crate) fn view_changes(&self, actor: &str) -> Result<Changes, Response> {
        let mut targets = self.dirty_targets(Some(actor));
        targets.sort();
        self.check_targets_fresh(&targets)?;
        Ok(self.dirty_changes(targets))
    }

    /// Without `all`, commit only the actor's own work: a bare commit takes
    /// the files the actor staged, and a file that holds another actor's
    /// staged edits is refused.
    pub(crate) fn commit(
        &mut self,
        paths: &[String],
        actor: &str,
        all: bool,
        json: bool,
    ) -> (Response, Vec<Event>) {
        let targets = match self.resolve_commit_targets(paths, (!all).then_some(actor)) {
            Ok(targets) => targets,
            Err(resp) => return (resp, vec![]),
        };

        if targets.is_empty() {
            return self.nothing_to_commit(actor, json);
        }

        let checked = self
            .check_targets_contained(&targets)
            .and_then(|()| self.check_renames_whole(&targets))
            .and_then(|()| self.check_targets_fresh(&targets));
        if let Err(resp) = checked {
            return (resp, vec![]);
        }

        let mut written = Vec::new();
        let mut file_stats = Vec::new();
        let (mut total_added, mut total_removed) = (0u64, 0u64);
        let deadline = diff_deadline();
        let changes = self.dirty_changes(targets);
        let failure = self.write_changes(&changes).err();
        let files = changes
            .files
            .iter()
            .map(|(rel, bytes)| (rel, sha256_hex(bytes)));
        let removed = changes.removed.iter().map(|rel| (rel, String::new()));
        for (rel, disk_hash) in files.chain(removed) {
            if failure
                .as_ref()
                .is_some_and(|err| !err.written.contains(rel))
            {
                continue;
            }
            let Some(stat) = self.settle_buffer(rel, disk_hash, deadline) else {
                continue;
            };
            total_added = total_added.saturating_add(stat.lines_added);
            total_removed = total_removed.saturating_add(stat.lines_removed);
            written.push(stat.path.clone());
            file_stats.push(stat);
        }
        if let Some(err) = failure {
            let message = write_failure_message(&err);
            let events = if written.is_empty() {
                vec![]
            } else {
                self.finalize_written_commit(actor, written).1
            };
            return (Response::err(5, message), events);
        }

        if written.is_empty() {
            return self.nothing_to_commit(actor, json);
        }

        let written_for_resp = written.clone();
        let (committed_tx_ids, events) = self.finalize_written_commit(actor, written);

        let resp = build_commit_response(
            actor,
            &written_for_resp,
            &file_stats,
            total_added,
            total_removed,
            &committed_tx_ids,
            json,
        );
        (resp, events)
    }

    /// Edits that cancel out leave nothing to write, but their transactions
    /// are finished, so mark them committed and let the caller persist it.
    fn nothing_to_commit(&mut self, actor: &str, json: bool) -> (Response, Vec<Event>) {
        let resp = build_empty_commit_response(actor, json);
        let tx_ids = self.mark_committed_transactions();
        if tx_ids.is_empty() {
            return (resp, vec![]);
        }
        self.drop_old_finished_txs();
        let events = vec![Event::Committed {
            files: vec![],
            tx_ids,
            actor: actor.to_string(),
        }];
        self.record_events(&events);
        (resp, events)
    }

    fn mark_committed_transactions(&mut self) -> Vec<u64> {
        let mut committed_tx_ids = Vec::new();
        for tx in &mut self.tx_log {
            if tx.status != TxStatus::Staged {
                continue;
            }
            let all_clean = tx
                .files
                .iter()
                .all(|file| self.buffers.get(file).is_none_or(|buf| !buf.is_dirty()));
            if all_clean {
                tx.status = TxStatus::Committed;
                committed_tx_ids.push(tx.id);
            }
        }
        committed_tx_ids
    }

    fn check_partial_reload(&self, target_set: &BTreeSet<PathBuf>) -> Result<(), Response> {
        for tx in &self.tx_log {
            if tx.status != TxStatus::Staged {
                continue;
            }
            let mut matched = None;
            let mut missing = None;
            for file in &tx.files {
                if target_set.contains(file) {
                    if matched.is_none() {
                        matched = Some(file);
                    }
                } else if missing.is_none() {
                    missing = Some(file);
                }
            }
            if let (Some(targeted), Some(other)) = (matched, missing) {
                return Err(Response::err(
                    3,
                    format!(
                        "cannot partially reload {}: staged tx#{} also modified {}; reload all affected files or run `tx reload`\n",
                        targeted.display(),
                        tx.id,
                        other.display()
                    ),
                ));
            }
        }
        Ok(())
    }

    /// True when `rel` no longer names its own file.
    fn path_moved(&self, rel: &Path) -> bool {
        let resolved = self.store.resolve_rel_path(&rel.to_string_lossy());
        !resolved.is_ok_and(|resolved| resolved == rel)
    }

    fn resolve_reload_targets(&self, paths: &[String]) -> Result<BTreeSet<PathBuf>, Response> {
        let mut target_set = BTreeSet::new();
        if paths.is_empty() {
            for path in self.buffers.keys() {
                target_set.insert(path.clone());
            }
            return Ok(target_set);
        }
        for path in paths {
            // A stored path that became a symlink or changed case must stay reachable.
            let key = Path::new(path.strip_prefix("./").unwrap_or(path));
            if self.buffers.contains_key(key) && self.path_moved(key) {
                target_set.insert(key.to_path_buf());
                continue;
            }
            match self.store.resolve_rel_path(path) {
                Ok(rel) => {
                    let below = self.buffers.keys().filter(|held| held.starts_with(&rel));
                    let below: Vec<PathBuf> = below.cloned().collect();
                    if below.is_empty() {
                        target_set.insert(rel);
                    }
                    target_set.extend(below);
                }
                Err(err) => return Err(Response::err(3, format!("{err}\n"))),
            }
        }
        Ok(target_set)
    }

    fn reload_buffer(&self, rel: &Path) -> Result<Buffer, String> {
        let bytes = read_loadable(&self.store, rel)?;
        reloaded_buffer(rel, &bytes, self.buffers.get(rel))
    }

    pub(crate) fn reload(&mut self, paths: &[String]) -> (Response, Vec<Event>) {
        let target_set = match self.resolve_reload_targets(paths) {
            Ok(targets) => targets,
            Err(resp) => return (resp, vec![]),
        };
        if let Err(resp) = self.check_partial_reload(&target_set) {
            return (resp, vec![]);
        }

        let mut loaded = Vec::new();
        let mut removed = Vec::new();
        let mut affected_set = BTreeSet::new();
        for rel in target_set {
            if !self.store.exists(&rel) || self.path_moved(&rel) {
                if self.buffers.contains_key(&rel) {
                    affected_set.insert(rel.clone());
                    removed.push(rel);
                    continue;
                }
                return (
                    Response::err(
                        3,
                        format!("cannot read {}: file does not exist\n", rel.display()),
                    ),
                    vec![],
                );
            }
            // A bare reload drops a clean buffer that no longer loads, as it
            // does for a deleted file. A dirty buffer keeps the error.
            let droppable =
                paths.is_empty() && self.buffers.get(&rel).is_some_and(|old| !old.is_dirty());
            let buf = match self.reload_buffer(&rel) {
                Ok(buf) => buf,
                Err(_) if droppable => {
                    affected_set.insert(rel.clone());
                    removed.push(rel);
                    continue;
                }
                Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
            };
            affected_set.insert(rel.clone());
            loaded.push((rel, buf));
        }

        let reloaded = loaded.len();
        let removed_count = removed.len();
        for rel in removed {
            self.buffers.remove(&rel);
        }
        for (rel, buf) in loaded {
            self.buffers.insert(rel, buf);
        }

        let mut events = Vec::new();
        for tx in &mut self.tx_log {
            if tx.status != TxStatus::Staged {
                continue;
            }
            if tx.files.iter().any(|file| affected_set.contains(file)) {
                tx.status = TxStatus::Reverted;
                events.push(Event::TxReverted {
                    tx_id: tx.id,
                    actor: "reload".into(),
                });
            }
        }
        self.drop_old_finished_txs();
        self.record_events(&events);
        let message = reload_message(reloaded, removed_count);
        (Response::ok(message), events)
    }
}

fn reload_message(reloaded: usize, removed: usize) -> String {
    if removed == 0 {
        format!("RELOADED {reloaded} buffers from disk\n")
    } else {
        format!("RELOADED {reloaded} buffers from disk (removed {removed} deleted)\n")
    }
}

fn json_response(payload: serde_json::Value) -> Response {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
    Response::ok_with_data(text, payload)
}

/// What a commit does to the disk, and what a view shows over it.
#[derive(Default)]
pub(crate) struct Changes {
    pub(crate) files: Vec<(PathBuf, Vec<u8>)>,
    /// The mode of each renamed file.
    pub(crate) modes: BTreeMap<PathBuf, u32>,
    pub(crate) removed: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
struct CommittedFileStat {
    path: String,
    lines_added: u64,
    lines_removed: u64,
}

fn write_failure_message(err: &WriteAllError) -> String {
    if err.written.is_empty() {
        return format!("{}\n", err.message);
    }
    let mut names = String::new();
    for path in &err.written {
        if !names.is_empty() {
            names.push_str(", ");
        }
        names.push_str(&path.display().to_string());
    }
    format!("{}; already written: {names}\n", err.message)
}

/// The largest file that `peek`, `exec`, and `reload` load into a buffer.
/// A buffer holds one string for each line, and the state database stores it.
pub const MAX_LOAD_BYTES: usize = 32 * 1024 * 1024;

/// Read the bytes of `rel` for a buffer. Refuse a file over `MAX_LOAD_BYTES`.
fn read_loadable(store: &impl FileStore, rel: &Path) -> Result<Vec<u8>, String> {
    // A NUL check length of 0 turns the check off, so `None` means too large.
    let Some(bytes) = store.read_bytes_capped(rel, MAX_LOAD_BYTES, 0)? else {
        return Err(format!(
            "cannot load {}: the file is larger than the {} MiB limit",
            rel.display(),
            MAX_LOAD_BYTES / (1024 * 1024)
        ));
    };
    Ok(bytes)
}

/// Build a buffer from fresh disk bytes. It jumps two versions past the old
/// buffer, so `check_history_reaches` rejects every version a client holds.
pub(crate) fn reloaded_buffer(
    rel: &Path,
    bytes: &[u8],
    old: Option<&Buffer>,
) -> Result<Buffer, String> {
    let mut buf = Buffer::from_bytes(rel.to_path_buf(), bytes)?;
    if let Some(old) = old {
        buf.version = old.version.saturating_add(2);
        buf.base_version = buf.version;
    }
    Ok(buf)
}

/// True when every edit of another actor since `seen` lies in the sorted,
/// disjoint line ranges of `shown`.
fn shows_changes_since(buf: &Buffer, seen: u64, shown: &[(usize, usize)], actor: &str) -> bool {
    let last = buf.lines.len();
    let mut next = 1;
    // The end of the file closes the last gap.
    shown
        .iter()
        .copied()
        .chain([(last + 1, last)])
        .all(|(start, end)| {
            let ok = start <= next || buf.check_others_since(seen, next, start - 1, actor).is_ok();
            next = end + 1;
            ok
        })
}

fn build_empty_commit_response(actor: &str, json: bool) -> Response {
    let payload = serde_json::json!({
        "committed": false,
        "files_modified": [],
        "files": [],
        "lines_added": 0,
        "lines_removed": 0,
        "tx_ids": [],
        "actor": actor,
    });
    if json {
        return json_response(payload);
    }
    Response::ok_with_data("nothing to commit\n", payload)
}

fn build_commit_response(
    actor: &str,
    written: &[String],
    file_stats: &[CommittedFileStat],
    lines_added: u64,
    lines_removed: u64,
    tx_ids: &[u64],
    json: bool,
) -> Response {
    let payload = serde_json::json!({
        "committed": !written.is_empty(),
        "files_modified": written,
        "files": file_stats,
        "lines_added": lines_added,
        "lines_removed": lines_removed,
        "tx_ids": tx_ids,
        "actor": actor,
    });
    if json {
        return json_response(payload);
    }
    let out = format!(
        "COMMITTED {} files: {}\n",
        written.len(),
        written.join(", ")
    );
    Response::ok_with_data(out, payload)
}

#[derive(Debug, Default, Serialize)]
struct AgentStats {
    tx_count: usize,
    staged_count: usize,
    added: usize,
    removed: usize,
    /// Unix ms of the oldest and the newest known time of the actor's txs.
    first_at_ms: u64,
    last_at_ms: u64,
    files: BTreeSet<String>,
}

/// An outline as text, with the lines it covers and the lines it shows.
struct OutlineView {
    text: String,
    start: usize,
    end: usize,
    shown: Vec<(usize, usize)>,
}

/// The folds of the whole of `buf`, or of the block at `line`.
fn outline_view(buf: &Buffer, line: Option<usize>) -> Result<OutlineView, String> {
    let line_count = buf.lines.len();
    let (start, end, entries) = match line {
        None => (1, line_count, outline_entries(&buf.lines, 1, line_count)),
        Some(line) => outline_block(&buf.lines, line)?,
    };
    let mut shown = Vec::new();
    for entry in &entries {
        if let OutlineEntry::Line(number) = entry {
            shown.push((*number, *number));
        }
    }
    let range = if line.is_some() {
        format!("{start}-{end} ")
    } else {
        String::new()
    };
    let mut text = format!(
        "{}@v{}  outline {range}({}/{} lines)\n",
        buf.rel_path.display(),
        buf.version,
        shown.len(),
        end + 1 - start
    );
    for entry in &entries {
        match *entry {
            OutlineEntry::Line(number) => {
                text.push_str(&buf.numbered_line(number).unwrap_or_default());
            }
            OutlineEntry::Fold {
                start: from,
                end: to,
            } => {
                let _ = writeln!(text, "  ... ({} lines)", to + 1 - from);
            }
        }
    }
    Ok(OutlineView {
        text,
        start,
        end,
        shown,
    })
}

fn validate_peek_range(
    line_count: usize,
    start: Option<usize>,
    end: Option<usize>,
) -> Result<(usize, usize), String> {
    if start == Some(0) || end == Some(0) {
        return Err("line numbers are 1-based\n".into());
    }
    let req_start = start.unwrap_or(1);
    if line_count > 0 && req_start > line_count {
        return Err(format!(
            "start line {req_start} out of bounds (file has {line_count} lines)\n"
        ));
    }
    if let Some(req_end) = end
        && req_end < req_start
    {
        return Err(format!("invalid line range {req_start}-{req_end}\n"));
    }
    let clamped_end = end
        .unwrap_or_else(|| req_start.saturating_add(50))
        .min(line_count.max(1));
    Ok((req_start, clamped_end))
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "load_limit_tests.rs"]
mod load_limit_tests;
