use crate::pending::filter_diff_for_path;
use crate::store::{FileStore, WriteAllError, resolve_user_path};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tx_domain::block::{BlockKind, select_block};
use tx_domain::buffer::{Buffer, diff_deadline, sha256_hex};
use tx_domain::protocol::{
    ConflictInfo, Event, FileSummary, FocusInfo, Response, StagedFile, TxFileDiff, TxSummary,
    WorkspaceView,
};
use tx_domain::quickfix::parse_hunk_span;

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
    pub diff: String,
    pub inverse_ops: Vec<InverseSplice>,
}

/// Newest finished txs that the log keeps; older ones leave memory and SQLite.
pub const FINISHED_TX_LIMIT: usize = 1000;
const MAX_RECENT_CONFLICTS: usize = 20;
const DEFAULT_SNAPSHOT_LIMIT: usize = 100;

#[derive(Debug, Clone)]
pub struct WorkspaceSnapshot {
    pub next_tx_id: u64,
    pub state_seq: u64,
    pub buffers: Vec<Buffer>,
    pub tx_log: Vec<TxRecord>,
    pub last_focus: Option<FocusInfo>,
    pub recent_conflicts: Vec<ConflictInfo>,
    /// The version at which each actor last read each file.
    pub reads: Vec<(String, PathBuf, u64)>,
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
    last_focus: Option<FocusInfo>,
    recent_conflicts: Vec<ConflictInfo>,
    /// The version of each file that each actor last read with `peek` or
    /// `find`, keyed by actor and path.
    pub(crate) reads: HashMap<(String, PathBuf), u64>,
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
            last_focus: None,
            recent_conflicts: Vec::new(),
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

    pub(crate) fn last_focus(&self) -> Option<&FocusInfo> {
        self.last_focus.as_ref()
    }

    pub(crate) fn recent_conflicts(&self) -> &[ConflictInfo] {
        &self.recent_conflicts
    }

    pub(crate) fn record_events(&mut self, events: &[Event]) {
        for event in events {
            self.state_seq = self.state_seq.saturating_add(1);
            match event {
                Event::Focus {
                    actor,
                    path,
                    start,
                    end,
                    action,
                } => {
                    self.last_focus = Some(FocusInfo {
                        actor: actor.clone(),
                        path: path.clone(),
                        start: *start,
                        end: *end,
                        action: action.clone(),
                    });
                }
                Event::Conflict {
                    actor,
                    path,
                    reason,
                } => {
                    self.recent_conflicts.push(ConflictInfo {
                        actor: actor.clone(),
                        path: path.clone(),
                        // The full reason is in the event; status shows its first line.
                        reason: reason.lines().next().unwrap_or_default().to_string(),
                    });
                    self.trim_recent_conflicts();
                }
                _ => {}
            }
        }
    }

    /// Drop the oldest conflicts above `MAX_RECENT_CONFLICTS`.
    fn trim_recent_conflicts(&mut self) {
        if self.recent_conflicts.len() > MAX_RECENT_CONFLICTS {
            let excess = self.recent_conflicts.len() - MAX_RECENT_CONFLICTS;
            self.recent_conflicts.drain(0..excess);
        }
    }

    pub(crate) fn restore_snapshot(&mut self, snapshot: WorkspaceSnapshot) {
        self.next_tx_id = snapshot.next_tx_id.max(1);
        self.state_seq = snapshot.state_seq;
        self.buffers.clear();
        for buf in snapshot.buffers {
            self.buffers.insert(buf.rel_path.clone(), buf);
        }
        self.tx_log = snapshot.tx_log;
        self.last_focus = snapshot.last_focus;
        self.recent_conflicts = snapshot.recent_conflicts;
        self.reads.clear();
        for (actor, rel, version) in snapshot.reads {
            self.reads.insert((actor, rel), version);
        }
        self.trim_recent_conflicts();
    }

    pub(crate) fn ensure_loaded(&mut self, rel: &Path) -> Result<&mut Buffer, (i32, String)> {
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
        let buf = Buffer::from_bytes(rel.to_path_buf(), &bytes).map_err(|err| (3, err))?;
        self.buffers.insert(rel.to_path_buf(), buf);
        Ok(self.buffers.get_mut(rel).expect("just inserted"))
    }

    /// Note that `actor` read the `shown` line ranges of `rel` at `version`.
    /// An edit by text anchor checks the edits of other actors from the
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
        self.reads
            .insert((actor.to_string(), rel.to_path_buf()), version);
    }

    /// Each (actor, file, version) read, sorted.
    pub(crate) fn read_entries(&self) -> Vec<(String, PathBuf, u64)> {
        let mut entries = Vec::with_capacity(self.reads.len());
        for ((actor, rel), version) in &self.reads {
            entries.push((actor.clone(), rel.clone(), *version));
        }
        entries.sort();
        entries
    }

    /// The version at which `actor` last read `rel`, if it read it.
    pub(crate) fn last_read(&self, actor: &str, rel: &Path) -> Option<u64> {
        self.reads
            .get(&(actor.to_string(), rel.to_path_buf()))
            .copied()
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
        }];
        self.record_events(&events);
        (Response::ok(view), events)
    }

    fn check_undo_safe(&self, idx: usize) -> Result<(), Response> {
        let target = &self.tx_log[idx];
        for newer in &self.tx_log[idx + 1..] {
            if newer.status != TxStatus::Committed {
                continue;
            }
            for file in &target.files {
                if newer.files.contains(file) {
                    return Err(Response::err(
                        3,
                        format!(
                            "cannot undo tx#{}: newer committed tx#{} modified {}\n",
                            target.id,
                            newer.id,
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
                .rposition(|tx| tx.status == TxStatus::Staged),
        };
        let Some(idx) = idx else {
            return (Response::err(3, "no staged transaction to undo\n"), vec![]);
        };
        let latest = &self.tx_log[idx];
        if tx_id.is_none() && latest.actor != actor {
            let reason = format!(
                "latest staged tx#{} is by {}; pass its id to undo it\n",
                latest.id, latest.actor
            );
            return (Response::err(3, reason), vec![]);
        }

        let latest_staged = self
            .tx_log
            .iter()
            .rposition(|tx| tx.status == TxStatus::Staged);
        if latest_staged != Some(idx) {
            return (
                Response::err(
                    3,
                    "v0 undo reverts the latest staged tx first; undo newer staged txs before older ones\n",
                ),
                vec![],
            );
        }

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
            }
        }
        self.tx_log[idx].status = TxStatus::Reverted;
        self.drop_old_finished_txs();

        let events = vec![Event::TxReverted {
            tx_id: target_id,
            actor: actor.to_string(),
        }];
        self.record_events(&events);
        (Response::ok(format!("REVERTED tx#{target_id}\n")), events)
    }

    pub(crate) fn status(&self, json: bool) -> Response {
        let open = self.open_rows.unwrap_or(self.buffers.len());
        let mut dirty_files = BTreeMap::new();
        for (path, buf) in &self.buffers {
            if buf.is_dirty() {
                dirty_files.insert(path.display().to_string(), buf.version);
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
            let _ = writeln!(out, "  M {path}@v{ver}");
        }
        Response::ok_with_data(out, payload)
    }

    pub(crate) fn log(&self, limit: usize, json: bool, by: Option<&str>) -> Response {
        let items: Vec<TxSummary> = self
            .tx_log
            .iter()
            .rev()
            .filter(|tx| by.is_none_or(|actor| tx.actor == actor))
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
                "#{} [{}] {} (+{} -{}) {} - {}",
                item.id,
                item.status,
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
                "{actor}  tx:{} (staged:{})  +{} -{}  files: {}",
                info.tx_count,
                info.staged_count,
                info.added,
                info.removed,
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
    ) -> Option<Unwound> {
        let mut lines = buf.lines.clone();
        let mut origin = Vec::with_capacity(lines.len());
        for index in 0..lines.len() {
            origin.push(Some(index));
        }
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
                origin.splice(idx..end_idx, vec![None; inverse.removed_lines.len()]);
            }
        }
        Some(Unwound { lines, origin })
    }

    fn without_actor_lines(
        &self,
        rel: &Path,
        buf: &Buffer,
        post_base_tx_ids: &BTreeSet<u64>,
        actor: &str,
    ) -> Option<Vec<String>> {
        let unwound = self.unwound_lines(rel, buf, post_base_tx_ids, |tx| tx.actor == actor)?;
        Some(unwound.lines)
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
                .tx_log
                .iter()
                .find(|entry| entry.id == delta.tx_id && entry.status == TxStatus::Staged)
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
                self.without_actor_lines(rel, buf, &post_base_tx_ids, actor)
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
        let last_focus = match (&self.last_focus, by) {
            (Some(focus), Some(actor)) if focus.actor != actor => None,
            (focus, _) => focus.clone(),
        };
        let mut recent_conflicts = Vec::new();
        for conflict in &self.recent_conflicts {
            if let Some(actor) = by
                && conflict.actor != actor
            {
                continue;
            }
            recent_conflicts.push(conflict.clone());
        }
        WorkspaceView {
            state_seq: self.state_seq,
            txs,
            last_focus,
            recent_conflicts,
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

    pub(crate) fn get_staged_file(&self, path: &str) -> Response {
        let rel = match self.store.resolve_rel_path(path) {
            Ok(resolved) => resolved,
            Err(err) => return Response::err(3, format!("{err}\n")),
        };
        let Some(buf) = self.buffers.get(&rel) else {
            return Response::err(3, format!("{} is not staged in workspace\n", rel.display()));
        };
        if !buf.is_dirty() {
            return Response::err(3, format!("{} is not staged in workspace\n", rel.display()));
        }
        let staged = StagedFile {
            path: rel.display().to_string(),
            version: buf.version,
            lines: buf.lines.clone(),
            changed_lines: buf.changed_line_numbers(diff_deadline()),
            trailing_newline: buf.trailing_newline,
            crlf: buf.crlf,
            bom: buf.bom,
        };
        let payload = serde_json::to_value(&staged).unwrap_or(serde_json::Value::Null);
        let text = buf.viewport(1, buf.lines.len().max(1), 0);
        Response::ok_with_data(text, payload)
    }

    pub(crate) fn get_tx_file_diff(&mut self, tx_id: u64, path: &str) -> Response {
        let rel = match self.store.resolve_rel_path(path) {
            Ok(resolved) => resolved,
            Err(err) => return Response::err(3, format!("{err}\n")),
        };
        let Some(target) = self.tx_record(tx_id) else {
            return Response::err(3, format!("tx#{tx_id} not found\n"));
        };
        if target.status == TxStatus::Reverted {
            return Response::err(3, format!("tx#{tx_id} was reverted\n"));
        }
        if !target.files.contains(&rel) {
            return Response::err(3, format!("tx#{tx_id} did not modify {}\n", rel.display()));
        }
        let Some(buf) = self.buffers.get(&rel) else {
            return Response::err(
                3,
                format!(
                    "tx#{tx_id} diff is no longer available for {} after reload\n",
                    rel.display()
                ),
            );
        };
        if !buf.has_delta_for(tx_id) {
            // A kept committed delta means pruning dropped the older ones; a reload keeps none.
            let pruned = buf
                .history
                .first()
                .is_some_and(|delta| delta.version <= buf.base_version);
            let cause = if pruned {
                "was pruned after commit"
            } else {
                "after reload"
            };
            return Response::err(
                3,
                format!(
                    "tx#{tx_id} diff is no longer available for {} ({cause})\n",
                    rel.display()
                ),
            );
        }
        let mut after_lines = buf.lines.clone();
        for tx in self.tx_log.iter().rev() {
            if tx.id <= tx_id || tx.status == TxStatus::Reverted {
                continue;
            }
            apply_tx_inverses(&mut after_lines, tx, &rel);
        }
        let mut before_lines = after_lines.clone();
        apply_tx_inverses(&mut before_lines, target, &rel);
        let diff = TxFileDiff {
            tx_id,
            path: rel.display().to_string(),
            before_lines,
            after_lines,
        };
        let payload = serde_json::to_value(&diff).unwrap_or(serde_json::Value::Null);
        Response::ok_with_data(String::new(), payload)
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

    fn staged_txs_on<'a>(&'a self, rel: &'a PathBuf) -> impl Iterator<Item = &'a TxRecord> {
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
            self.buffers
                .iter()
                .filter(|(path, buf)| {
                    buf.is_dirty()
                        && own.is_none_or(|actor| {
                            self.staged_txs_on(path).any(|tx| tx.actor == actor)
                        })
                })
                .map(|(path, _)| path.clone())
                .collect()
        } else {
            let mut out = Vec::new();
            for path in paths {
                out.push(resolve_user_path(&self.store, path)?);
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

    fn dirty_writes(&self, targets: Vec<PathBuf>) -> Vec<(PathBuf, Vec<u8>)> {
        let mut pending = Vec::new();
        for rel in targets {
            let Some(buf) = self.buffers.get(&rel) else {
                continue;
            };
            if buf.is_dirty() {
                pending.push((rel, buf.to_bytes()));
            }
        }
        pending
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

        if let Err(resp) = self.check_targets_contained(&targets) {
            return (resp, vec![]);
        }

        if let Err(stale_resp) = self.check_targets_fresh(&targets) {
            return (stale_resp, vec![]);
        }

        let mut written = Vec::new();
        let mut file_stats = Vec::new();
        let (mut total_added, mut total_removed) = (0u64, 0u64);
        let deadline = diff_deadline();
        let pending = self.dirty_writes(targets);
        let failure = self.store.write_all_atomic(&pending).err();
        for (rel, bytes) in &pending {
            if failure
                .as_ref()
                .is_some_and(|err| !err.written.contains(rel))
            {
                continue;
            }
            let Some(buf) = self.buffers.get_mut(rel) else {
                continue;
            };
            let (added, removed) = buf.diff_line_counts(deadline);
            buf.disk_hash = sha256_hex(bytes);
            buf.base_lines = std::sync::Arc::new(buf.lines.clone());
            buf.base_version = buf.version;
            buf.prune_history();
            // The written bytes of an empty file hold no BOM, as a fresh load would see.
            buf.bom &= !buf.lines.is_empty();
            let rel_str = rel.display().to_string();
            total_added = total_added.saturating_add(added);
            total_removed = total_removed.saturating_add(removed);
            file_stats.push(CommittedFileStat {
                path: rel_str.clone(),
                lines_added: added,
                lines_removed: removed,
            });
            written.push(rel_str);
        }
        if let Some(err) = failure {
            let message = write_failure_message(&err);
            let events = if written.is_empty() {
                vec![]
            } else {
                self.finalize_written_commit(actor, written).1
            };
            return (Response::err(3, message), events);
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

    fn resolve_reload_targets(&self, paths: &[String]) -> Result<BTreeSet<PathBuf>, Response> {
        let mut target_set = BTreeSet::new();
        if paths.is_empty() {
            for path in self.buffers.keys() {
                target_set.insert(path.clone());
            }
            return Ok(target_set);
        }
        for path in paths {
            match self.store.resolve_rel_path(path) {
                Ok(rel) => {
                    target_set.insert(rel);
                }
                Err(err) => return Err(Response::err(3, format!("{err}\n"))),
            }
        }
        Ok(target_set)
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
            if !self.store.exists(&rel) {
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
            let bytes = match read_loadable(&self.store, &rel) {
                Ok(bytes) => bytes,
                Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
            };
            let buf = match reloaded_buffer(&rel, &bytes, self.buffers.get(&rel)) {
                Ok(buf) => buf,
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
        let message = if removed_count == 0 {
            format!("RELOADED {reloaded} buffers from disk\n")
        } else {
            format!("RELOADED {reloaded} buffers from disk (removed {removed_count} deleted)\n")
        };
        (Response::ok(message), events)
    }
}

/// Buffer lines after an unwind. `origin` holds, for each line, its index in
/// the buffer, or `None` for a line that the unwind put back.
pub(crate) struct Unwound {
    pub(crate) lines: Vec<String>,
    pub(crate) origin: Vec<Option<usize>>,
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

fn parse_hunk_counts(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let mut parts = rest.split(' ');
    let (_, old_len) = parse_hunk_span(parts.next()?, '-')?;
    let (_, new_len) = parse_hunk_span(parts.next()?, '+')?;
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

fn apply_tx_inverses(lines: &mut Vec<String>, tx: &TxRecord, rel: &Path) {
    for inv in tx.inverse_ops.iter().rev() {
        if inv.path == rel {
            let idx = inv.start.saturating_sub(1).min(lines.len());
            let end_idx = idx.saturating_add(inv.inserted_len).min(lines.len());
            lines.splice(idx..end_idx, inv.removed_lines.iter().cloned());
        }
    }
}

fn json_response(payload: serde_json::Value) -> Response {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
    Response::ok_with_data(text, payload)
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
pub(crate) const MAX_LOAD_BYTES: usize = 32 * 1024 * 1024;

/// True when `bytes` can load as a buffer: within `MAX_LOAD_BYTES`, valid
/// UTF-8, and one line ending style.
pub(crate) fn is_loadable(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_LOAD_BYTES && Buffer::from_bytes(PathBuf::new(), bytes).is_ok()
}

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
