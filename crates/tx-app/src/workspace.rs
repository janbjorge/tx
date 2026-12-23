use crate::pending::filter_diff_for_path;
use crate::store::{FileStore, WriteAllError, resolve_user_path, write_refusal};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tx_domain::block::{BlockKind, OutlineEntry, outline_block, outline_entries, select_block_in};
use tx_domain::buffer::{Buffer, FileStyle, diff_deadline, sha256_hex};
use tx_domain::protocol::{Event, FileSummary, Response, TxSummary, WorkspaceView};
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
    #[serde(default)]
    pub style: Option<FileStyle>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxRecord {
    pub id: u64,
    pub actor: String,
    pub intent: String,
    #[serde(default)]
    pub script: String,
    pub status: TxStatus,
    pub files: Vec<PathBuf>,
    pub added: usize,
    pub removed: usize,
    /// Unix ms when the store saved the tx as staged; 0 when unknown.
    #[serde(default)]
    pub staged_at_ms: u64,
    /// Unix ms when the tx was committed or reverted; 0 while staged or unknown.
    #[serde(default)]
    pub done_at_ms: u64,
    pub diff: String,
    pub inverse_ops: Vec<InverseSplice>,
}

/// Newest finished txs that the log keeps; older ones leave memory and SQLite.
pub const FINISHED_TX_LIMIT: usize = 1000;
const DEFAULT_SNAPSHOT_LIMIT: usize = 100;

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
            match select_block_in(&buf.rel_path, &buf.lines, line, kind) {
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
        let line_count = buf.lines.len();
        let (start, end, entries) = match line {
            None => (1, line_count, outline_entries(&buf.lines, 1, line_count)),
            Some(line) => match outline_block(&buf.lines, line) {
                Ok(found) => found,
                Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
            },
        };
        let mut shown = Vec::new();
        for entry in &entries {
            if let OutlineEntry::Line(number) = entry {
                shown.push((*number, *number));
            }
        }
        let range = if line.is_some() {
            format!("{start}..{end} ")
        } else {
            String::new()
        };
        let mut out = format!(
            "{}@v{}  outline {range}({}/{} lines)\n",
            rel.display(),
            buf.version,
            shown.len(),
            end + 1 - start
        );
        for entry in &entries {
            match *entry {
                OutlineEntry::Line(number) => {
                    out.push_str(&buf.numbered_line(number).unwrap_or_default());
                }
                OutlineEntry::Fold {
                    start: from,
                    end: to,
                } => {
                    let _ = writeln!(out, "  ... ({} lines)", to + 1 - from);
                }
            }
        }
        let version = buf.version;
        self.note_read(actor, &rel, version, &shown);
        let events = vec![Event::Focus {
            actor: actor.to_string(),
            path: rel.display().to_string(),
            start,
            end: end.max(start),
            action: "outline".into(),
        }];
        self.record_events(&events);
        (Response::ok(out), events)
    }

    fn check_undo_safe(&self, idx: usize) -> Result<(), Response> {
        let target = &self.tx_log[idx];
        // The inverse splices hold line numbers from right after the edit, so a
        // later edit of the same file makes them wrong.
        for newer in &self.tx_log[idx + 1..] {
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

    pub(crate) fn undo(&mut self, tx_id: Option<u64>, actor: &str) -> (Response, Vec<Event>) {
        let idx = match tx_id {
            Some(id) => self
                .tx_log
                .iter()
                .position(|tx| tx.id == id && tx.status == TxStatus::Staged),
            None => self
                .tx_log
                .iter()
                .rposition(|tx| tx.status == TxStatus::Staged && tx.actor == actor),
        };
        let Some(idx) = idx else {
            let any_staged = self.tx_log.iter().any(|tx| tx.status == TxStatus::Staged);
            let reason = if tx_id.is_none() && any_staged {
                format!(
                    "no staged transaction by {actor} to undo; pass an id to undo one of another actor\n"
                )
            } else {
                "no staged transaction to undo\n".to_string()
            };
            return (Response::err(3, reason), vec![]);
        };

        if let Err(resp) = self.check_undo_safe(idx) {
            return (resp, vec![]);
        }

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
        self.drop_old_finished_txs();

        let events = vec![Event::TxReverted {
            tx_id: target_id,
            actor: actor.to_string(),
        }];
        self.record_events(&events);
        (Response::ok(format!("UNDONE tx#{target_id}\n")), events)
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

    pub(crate) fn log(
        &self,
        limit: usize,
        json: bool,
        by: Option<&str>,
        path: Option<&str>,
    ) -> Response {
        let rel = match path.map(|raw| self.store.resolve_rel_path(raw)).transpose() {
            Ok(rel) => rel,
            Err(err) => return Response::err(3, format!("{err}\n")),
        };
        let items: Vec<TxSummary> = self
            .tx_log
            .iter()
            .rev()
            .filter(|tx| by.is_none_or(|actor| tx.actor == actor))
            .filter(|tx| rel.as_ref().is_none_or(|rel| tx.files.contains(rel)))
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

    pub(crate) fn diff(
        &self,
        path: Option<&str>,
        tx_id: Option<u64>,
        by: Option<&str>,
    ) -> Response {
        let deadline = diff_deadline();
        if let Some(id) = tx_id {
            return match self.tx_record(id) {
                Some(tx) => Response::ok(tx.diff.clone()),
                None => Response::err(3, format!("tx#{id} not found\n")),
            };
        }
        if let Some(actor) = by {
            let target_rel = match path {
                Some(raw_path) => match self.store.resolve_rel_path(raw_path) {
                    Ok(rel) => Some(rel),
                    Err(err) => return Response::err(3, format!("{err}\n")),
                },
                None => None,
            };
            let mut out = String::new();
            for tx in &self.tx_log {
                if tx.status != TxStatus::Staged || tx.actor != actor {
                    continue;
                }
                let mut pending = self.pending_diff(tx);
                if let Some(ref rel) = target_rel {
                    pending = filter_diff_for_path(&pending, rel);
                }
                if !pending.is_empty() {
                    let _ = writeln!(out, "# tx#{} {} - {}", tx.id, tx.actor, tx.intent);
                    out.push_str(&pending);
                }
            }
            return Response::ok(out);
        }
        if let Some(raw_path) = path {
            let rel = match self.store.resolve_rel_path(raw_path) {
                Ok(resolved) => resolved,
                Err(err) => return Response::err(3, format!("{err}\n")),
            };
            return match self.buffers.get(&rel) {
                Some(buf) => Response::ok(buf.full_unified_diff(deadline)),
                None => Response::ok(""),
            };
        }

        let mut paths: Vec<&PathBuf> = self.buffers.keys().collect();
        paths.sort();
        let mut out = String::new();
        for buf_path in paths {
            out.push_str(&self.buffers[buf_path].full_unified_diff(deadline));
        }
        Response::ok(out)
    }

    fn actor_diff_for_path(&self, rel: &Path, tx_ids: &BTreeSet<u64>) -> String {
        let mut out = String::new();
        for tx in &self.tx_log {
            if tx.status != TxStatus::Staged || !tx_ids.contains(&tx.id) {
                continue;
            }
            let filtered = filter_diff_for_path(&tx.diff, rel);
            if !filtered.is_empty() {
                out.push_str(&filtered);
            }
        }
        out
    }

    /// The lines of `buf` after the staged transactions that `unwind` picks
    /// leave it, and where each line came from. `None` means that an edit
    /// that stays overlaps an edit that leaves.
    pub(crate) fn unwound_lines(
        &self,
        rel: &Path,
        buf: &Buffer,
        post_base_tx_ids: &BTreeSet<u64>,
        unwind: impl Fn(&TxRecord) -> bool,
    ) -> Option<Vec<String>> {
        let mut lines = buf.lines.clone();
        let mut kept_deltas: Vec<KeptDelta> = Vec::new();
        for tx in self.tx_log.iter().rev() {
            if tx.status != TxStatus::Staged || !post_base_tx_ids.contains(&tx.id) {
                continue;
            }
            let leaves = unwind(tx);
            for inverse in tx.inverse_ops.iter().rev() {
                if inverse.path != rel {
                    continue;
                }
                if !leaves {
                    kept_deltas.push(KeptDelta {
                        start: inverse.start,
                        old_len: inverse.removed_lines.len(),
                        new_len: inverse.inserted_len,
                    });
                    continue;
                }
                let rebased_start = rebase_unwind_across_kept(
                    inverse.start,
                    inverse.inserted_len,
                    inverse.removed_lines.len(),
                    &mut kept_deltas,
                )?;
                let idx = rebased_start.saturating_sub(1);
                let end_idx = idx.saturating_add(inverse.inserted_len);
                if end_idx > lines.len() {
                    return None;
                }
                lines.splice(idx..end_idx, inverse.removed_lines.iter().cloned());
            }
        }
        Some(lines)
    }

    fn summarize_dirty_file(
        &self,
        rel: &Path,
        buf: &Buffer,
        by: Option<&str>,
        deadline: Option<Instant>,
    ) -> Option<FileSummary> {
        let mut post_base_tx_ids = BTreeSet::new();
        let mut staged_tx_ids = BTreeSet::new();
        let mut actors = BTreeSet::new();
        let mut all_actors = BTreeSet::new();
        let mut gross_touched = 0usize;
        for delta in &buf.history {
            if delta.version <= buf.base_version {
                continue;
            }
            let Some(tx) = self
                .tx_record(delta.tx_id)
                .filter(|entry| entry.status == TxStatus::Staged)
            else {
                continue;
            };
            post_base_tx_ids.insert(tx.id);
            all_actors.insert(tx.actor.as_str());
            if let Some(actor) = by
                && tx.actor != actor
            {
                continue;
            }
            staged_tx_ids.insert(tx.id);
            actors.insert(tx.actor.clone());
            gross_touched = gross_touched
                .saturating_add(delta.old_len)
                .saturating_add(delta.new_len);
        }
        if by.is_some() && staged_tx_ids.is_empty() {
            return None;
        }
        let (added, removed, diff) = if let Some(actor) = by
            && all_actors.len() > 1
        {
            if let Some(without_actor) =
                self.unwound_lines(rel, buf, &post_base_tx_ids, |tx| tx.actor == actor)
            {
                let mut view = buf.clone();
                view.base_lines = std::sync::Arc::new(without_actor);
                let (actor_added, actor_removed) = view.diff_line_counts(deadline);
                (actor_added, actor_removed, view.full_unified_diff(deadline))
            } else {
                let actor_diff = self.actor_diff_for_path(rel, &staged_tx_ids);
                let (actor_added, actor_removed) = count_diff_lines(&actor_diff);
                (actor_added, actor_removed, actor_diff)
            }
        } else {
            let (buf_added, buf_removed) = buf.diff_line_counts(deadline);
            (buf_added, buf_removed, buf.full_unified_diff(deadline))
        };
        let net_touched = usize::try_from(added.saturating_add(removed)).unwrap_or(usize::MAX);
        let churn = gross_touched.saturating_sub(net_touched);
        Some(FileSummary {
            path: rel.display().to_string(),
            version: buf.version,
            added,
            removed,
            tx_count: staged_tx_ids.len(),
            actors: actors.into_iter().collect(),
            churn,
            diff,
        })
    }

    fn collect_dirty_files(&self, by: Option<&str>) -> Vec<FileSummary> {
        let deadline = diff_deadline();
        let mut dirty_paths: Vec<&PathBuf> = Vec::new();
        for (path, buf) in &self.buffers {
            if buf.is_dirty() {
                dirty_paths.push(path);
            }
        }
        dirty_paths.sort();

        let mut summaries = Vec::new();
        for rel in dirty_paths {
            let buf = &self.buffers[rel];
            if let Some(summary) = self.summarize_dirty_file(rel, buf, by, deadline) {
                summaries.push(summary);
            }
        }
        summaries
    }

    pub(crate) fn snapshot_view(&self, limit: usize, by: Option<&str>) -> WorkspaceView {
        let effective_limit = if limit == 0 {
            DEFAULT_SNAPSHOT_LIMIT
        } else {
            limit
        };
        let mut txs = Vec::new();
        for tx in self.tx_log.iter().rev() {
            if let Some(actor) = by
                && tx.actor != actor
            {
                continue;
            }
            txs.push(tx.summary());
            if txs.len() >= effective_limit {
                break;
            }
        }
        WorkspaceView {
            state_seq: self.state_seq,
            txs,
            client_state: None,
        }
    }

    pub(crate) fn net_diff(&self, by: Option<&str>, path: Option<&str>) -> Response {
        let target_rel = match path {
            Some(raw_path) => match self.store.resolve_rel_path(raw_path) {
                Ok(rel) => Some(rel),
                Err(err) => return Response::err(3, format!("{err}\n")),
            },
            None => None,
        };
        let mut summaries = self.collect_dirty_files(by);
        if let Some(ref rel) = target_rel {
            let rel_str = rel.display().to_string();
            summaries.retain(|item| item.path == rel_str);
        }
        let payload = serde_json::to_value(&summaries).unwrap_or(serde_json::Value::Null);
        if summaries.is_empty() {
            return Response::ok_with_data("no modified files\n", payload);
        }
        let mut out = String::new();
        for item in &summaries {
            let _ = writeln!(
                out,
                "{}@v{} (+{} -{}, {} tx, actors: {})",
                item.path,
                item.version,
                item.added,
                item.removed,
                item.tx_count,
                item.actors.join(","),
            );
        }
        Response::ok_with_data(out, payload)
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

    /// A commit writes whole files, so writing a file that holds another
    /// actor's staged edits would write their unfinished work too.
    fn check_no_foreign_edits(&self, targets: &[PathBuf], actor: &str) -> Result<(), Response> {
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
        let targets = if paths.is_empty() {
            self.dirty_targets(own)
        } else {
            let mut out = Vec::new();
            for path in paths {
                let target = resolve_user_path(&self.store, path)?;
                // Two spellings of one path must not write the file twice.
                if !out.contains(&target) {
                    out.push(target);
                }
            }
            out
        };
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
    /// refusal, so a shared buffer shows its whole content. Reads only.
    pub(crate) fn view_changes(&self, actor: &str) -> Changes {
        let mut targets = self.dirty_targets(Some(actor));
        targets.sort();
        self.dirty_changes(targets)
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
                    target_set.insert(rel);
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

struct KeptDelta {
    start: usize,
    old_len: usize,
    new_len: usize,
}

fn rebase_unwind_across_kept(
    unwind_start: usize,
    unwind_old: usize,
    unwind_new: usize,
    kept_deltas: &mut [KeptDelta],
) -> Option<usize> {
    let mut pos = unwind_start;
    for delta in kept_deltas.iter_mut().rev() {
        let pos_end = pos.saturating_add(unwind_old);
        let delta_end = delta.start.saturating_add(delta.old_len);
        if pos_end <= delta.start {
            delta.start = delta
                .start
                .saturating_add(unwind_new)
                .saturating_sub(unwind_old);
        } else if delta_end <= pos {
            pos = pos
                .saturating_add(delta.new_len)
                .saturating_sub(delta.old_len);
        } else {
            return None;
        }
    }
    Some(pos)
}

/// The line count of a hunk span such as `-5,3`. A span with no count has 1.
fn hunk_len(token: &str, prefix: char) -> Option<usize> {
    let body = token.strip_prefix(prefix)?;
    let Some((_, len)) = body.split_once(',') else {
        return Some(1);
    };
    len.parse().ok()
}

fn parse_hunk_counts(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let mut parts = rest.split(' ');
    let old_len = hunk_len(parts.next()?, '-')?;
    let new_len = hunk_len(parts.next()?, '+')?;
    Some((old_len, new_len))
}

fn count_diff_lines(diff: &str) -> (u64, u64) {
    let mut added = 0u64;
    let mut removed = 0u64;
    let mut old_remaining = 0usize;
    let mut new_remaining = 0usize;
    for line in diff.lines() {
        if old_remaining == 0 && new_remaining == 0 {
            if line.starts_with("--- a/") || line.starts_with("+++ b/") {
                continue;
            }
            if let Some((old_len, new_len)) = parse_hunk_counts(line) {
                old_remaining = old_len;
                new_remaining = new_len;
            }
            continue;
        }
        if line.starts_with("\\ ") {
            continue;
        }
        if line.starts_with('+') {
            added = added.saturating_add(1);
            new_remaining = new_remaining.saturating_sub(1);
        } else if line.starts_with('-') {
            removed = removed.saturating_add(1);
            old_remaining = old_remaining.saturating_sub(1);
        } else if line.starts_with(' ') || line.is_empty() {
            old_remaining = old_remaining.saturating_sub(1);
            new_remaining = new_remaining.saturating_sub(1);
        }
    }
    (added, removed)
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
        return Err(format!("invalid line range {req_start}..{req_end}\n"));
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
