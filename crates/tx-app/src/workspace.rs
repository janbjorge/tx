use crate::store::FileStore;
use flate2::Compression;
use flate2::write::GzEncoder;
use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use tx_domain::block::{BlockKind, select_block};
use tx_domain::buffer::{Buffer, ConflictError, sha256_hex};
use tx_domain::metrics::MetricsTracker;
use tx_domain::protocol::{EditOp, Event, Response, TxSummary};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TxStatus {
    Staged,
    Committed,
    Reverted,
}

#[derive(Debug, Clone)]
struct InverseSplice {
    path: PathBuf,
    start: usize,
    inserted_len: usize,
    removed_lines: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TxRecord {
    pub id: u64,
    pub actor: String,
    pub intent: String,
    pub status: TxStatus,
    pub files: Vec<PathBuf>,
    pub added: usize,
    pub removed: usize,
    pub diff: String,
    inverse_ops: Vec<InverseSplice>,
}

impl TxRecord {
    pub fn summary(&self) -> TxSummary {
        TxSummary {
            id: self.id,
            actor: self.actor.clone(),
            intent: self.intent.clone(),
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

pub struct Workspace<S: FileStore> {
    store: S,
    pub buffers: HashMap<PathBuf, Buffer>,
    pub tx_log: Vec<TxRecord>,
    pub metrics: MetricsTracker,
    next_tx_id: u64,
}

impl<S: FileStore> Workspace<S> {
    pub fn new(store: S) -> Self {
        Self {
            store,
            buffers: HashMap::new(),
            tx_log: Vec::new(),
            metrics: MetricsTracker::default(),
            next_tx_id: 1,
        }
    }

    pub fn ensure_loaded(&mut self, rel: &Path) -> Result<&mut Buffer, (i32, String)> {
        if self.buffers.contains_key(rel) {
            match self.store.read_bytes(rel) {
                Ok(bytes) => {
                    let current_hash = sha256_hex(&bytes);
                    let buf = self.buffers.get_mut(rel).expect("checked contains_key");
                    if current_hash != buf.disk_hash {
                        if buf.is_dirty() {
                            return Err((
                                4,
                                format!(
                                    "STALE {} (modified externally on disk; run `tx reload {}` or `tx commit`)\n",
                                    rel.display(),
                                    rel.display()
                                ),
                            ));
                        }
                        let reloaded = Buffer::from_bytes(rel.to_path_buf(), &bytes)
                            .map_err(|err| (3, err))?;
                        *buf = reloaded;
                    }
                }
                Err(err) => {
                    let buf = self.buffers.get(rel).expect("checked contains_key");
                    if buf.is_dirty() {
                        return Err((
                            4,
                            format!(
                                "STALE {} (deleted or unreadable on disk; run `tx reload {}` or `tx commit`)\n",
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

        let bytes = self
            .store
            .read_bytes(rel)
            .map_err(|err| (3, format!("{err}\n")))?;
        let buf = Buffer::from_bytes(rel.to_path_buf(), &bytes).map_err(|err| (3, err))?;
        self.buffers.insert(rel.to_path_buf(), buf);
        Ok(self.buffers.get_mut(rel).expect("just inserted"))
    }

    pub fn find(
        &mut self,
        pattern: &str,
        paths: &[String],
        max: usize,
        actor: &str,
    ) -> (Response, Vec<Event>) {
        let re = match Regex::new(pattern) {
            Ok(compiled) => compiled,
            Err(err) => {
                return (
                    Response::err(3, format!("invalid regex '{pattern}': {err}\n")),
                    vec![],
                );
            }
        };

        let mut roots = Vec::new();
        for path in paths {
            match self.store.resolve_rel_path(path) {
                Ok(rel) => roots.push(rel),
                Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
            }
        }

        let mut hits = Vec::new();
        let mut truncated = false;
        for rel in self.store.list_files(&roots) {
            if let Some(buf) = self.buffers.get(&rel) {
                if scan_lines(&rel, buf.version, &buf.lines, &re, max, &mut hits) {
                    truncated = true;
                    break;
                }
                continue;
            }
            let Ok(bytes) = self.store.read_bytes(&rel) else {
                continue;
            };
            if bytes.contains(&0) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            if scan_lines(&rel, 1, text.lines(), &re, max, &mut hits) {
                truncated = true;
                break;
            }
        }

        self.metrics.record_find(actor);
        let stats_event = Event::StatsUpdated {
            stats: self.metrics.summary(None),
        };

        if hits.is_empty() && !truncated {
            return (Response::ok("0 matches\n"), vec![stats_event]);
        }
        let mut out = hits.join("");
        if truncated {
            out.push_str("... (more matches truncated; pass --max to see more)\n");
        }
        (Response::ok(out), vec![stats_event])
    }

    pub fn peek(
        &mut self,
        path: &str,
        start: Option<usize>,
        end: Option<usize>,
        block: Option<String>,
        actor: &str,
    ) -> (Response, Vec<Event>) {
        let rel = match self.store.resolve_rel_path(path) {
            Ok(resolved) => resolved,
            Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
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

        let full_file_bytes = buf.byte_len();
        let view = buf.viewport(view_start, view_end, 0);
        let returned_bytes = view.len();
        self.metrics
            .record_peek(actor, full_file_bytes, returned_bytes);
        let focus_ev = Event::Focus {
            actor: actor.to_string(),
            path: rel.display().to_string(),
            start: view_start,
            end: view_end,
            action: "peek".into(),
        };
        let stats_ev = Event::StatsUpdated {
            stats: self.metrics.summary(None),
        };
        (Response::ok(view), vec![focus_ev, stats_ev])
    }

    pub fn apply_batch(
        &mut self,
        ops: &[EditOp],
        actor: &str,
        intent: &str,
    ) -> (Response, Vec<Event>) {
        if ops.is_empty() {
            return (Response::err(3, "batch has 0 ops\n"), vec![]);
        }

        let needed_paths = match self.preload_batch_paths(ops) {
            Ok(paths) => paths,
            Err((code, msg)) => return (Response::err(code, msg), vec![]),
        };

        let mut staged: HashMap<PathBuf, Buffer> = needed_paths
            .iter()
            .map(|path| (path.clone(), self.buffers[path].clone()))
            .collect();

        let tx_id = self.next_tx_id;
        let acc = match self.stage_ops(&mut staged, ops, actor, tx_id) {
            Ok(acc) => acc,
            Err((code, msg, conflict_path)) => {
                let events = if code == 2 {
                    vec![Event::Conflict {
                        actor: actor.to_string(),
                        path: conflict_path.unwrap_or_default(),
                        reason: msg.lines().next().unwrap_or("conflict").to_string(),
                    }]
                } else {
                    vec![]
                };
                return (Response::err(code, msg), events);
            }
        };

        for (path, buf) in staged {
            self.buffers.insert(path, buf);
        }
        self.next_tx_id += 1;

        let record = TxRecord {
            id: tx_id,
            actor: actor.to_string(),
            intent: intent.to_string(),
            status: TxStatus::Staged,
            files: acc.touched_files.into_iter().collect(),
            added: acc.added,
            removed: acc.removed,
            diff: acc.combined_diff.clone(),
            inverse_ops: acc.inverse_ops,
        };
        let tx_summary = record.summary();
        self.tx_log.push(record);
        self.metrics.record_edit(actor, acc.output_bytes_saved);

        let mut out = String::new();
        for header in acc.summary_lines {
            let _ = writeln!(out, "OK tx#{tx_id} {header}");
        }
        out.push_str(&acc.combined_diff);

        (
            Response::ok(out),
            vec![
                Event::TxApplied { tx: tx_summary },
                Event::StatsUpdated {
                    stats: self.metrics.summary(None),
                },
            ],
        )
    }

    fn stage_ops(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        ops: &[EditOp],
        actor: &str,
        tx_id: u64,
    ) -> Result<BatchAccumulator, OpErr> {
        let mut acc = BatchAccumulator::default();
        for op in ops {
            let applied = self.apply_single_op_staged(staged, op, actor, tx_id)?;
            acc.added += applied.added;
            acc.removed += applied.removed;
            acc.output_bytes_saved = acc
                .output_bytes_saved
                .saturating_add(applied.output_bytes_saved);
            acc.touched_files.extend(applied.paths);
            acc.inverse_ops.extend(applied.inverses);
            acc.summary_lines.push(applied.header);
            acc.combined_diff.push_str(&applied.diff);
        }
        Ok(acc)
    }

    fn preload_batch_paths(&mut self, ops: &[EditOp]) -> Result<BTreeSet<PathBuf>, (i32, String)> {
        let mut needed = BTreeSet::new();
        for op in ops {
            let paths: Vec<&str> = match op {
                EditOp::Replace { path, .. }
                | EditOp::Insert { path, .. }
                | EditOp::Delete { path, .. } => vec![path.as_str()],
                EditOp::Move { path, to_path, .. } => vec![path.as_str(), to_path.as_str()],
            };
            for path in paths {
                let rel = self
                    .store
                    .resolve_rel_path(path)
                    .map_err(|err| (3, format!("{err}\n")))?;
                self.ensure_loaded(&rel)?;
                needed.insert(rel);
            }
        }
        Ok(needed)
    }

    fn apply_single_op_staged(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        op: &EditOp,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        match op {
            EditOp::Replace { path, text, .. } => self.stage_span_splice(
                staged,
                path,
                TargetSpec::from_op(op),
                Some(text),
                actor,
                tx_id,
            ),
            EditOp::Delete { path, .. } => {
                self.stage_span_splice(staged, path, TargetSpec::from_op(op), None, actor, tx_id)
            }
            EditOp::Insert {
                path,
                version,
                pos,
                r#match,
                raw,
                text,
            } => self.stage_insert(
                staged,
                path,
                *version,
                pos,
                r#match.as_deref(),
                *raw,
                text,
                actor,
                tx_id,
            ),
            EditOp::Move {
                path,
                to_path,
                to_version,
                to_pos,
                to_match,
                ..
            } => {
                let dest = MoveDest {
                    path: to_path,
                    version: *to_version,
                    pos: to_pos,
                    anchor_match: to_match.as_deref(),
                };
                self.stage_move(staged, path, TargetSpec::from_op(op), dest, actor, tx_id)
            }
        }
    }

    fn stage_span_splice(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        path: &str,
        spec: TargetSpec<'_>,
        replacement: Option<&str>,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let rel = self
            .store
            .resolve_rel_path(path)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        let buf = staged.get_mut(&rel).expect("preloaded");
        let (start, end, shift) = resolve_target_range(buf, spec)?;
        let old_len = end - start + 1;
        let new_lines = replacement.map_or_else(Vec::new, split_input_text);
        let new_len = new_lines.len();
        let (removed_lines, diff) = buf.apply_splice(start, old_len, new_lines, actor, tx_id);
        let removed_bytes = lines_byte_len(&removed_lines);
        let output_bytes_saved = removed_bytes.saturating_sub(spec.anchor_bytes());
        let header = if replacement.is_some() {
            format!("{}@v{} (rebased {shift:+})", rel.display(), buf.version)
        } else {
            format!(
                "{}@v{} (deleted {old_len} lines, rebased {shift:+})",
                rel.display(),
                buf.version
            )
        };
        let labeled_diff = format!("--- a/{}\n+++ b/{}\n{diff}", rel.display(), rel.display());
        Ok(AppliedOpOutput {
            paths: vec![rel.clone()],
            added: new_len,
            removed: old_len,
            output_bytes_saved,
            header,
            diff: labeled_diff,
            inverses: vec![InverseSplice {
                path: rel,
                start,
                inserted_len: new_len,
                removed_lines,
            }],
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal staging helper matching EditOp::Insert fields"
    )]
    fn stage_insert(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        path: &str,
        version: u64,
        pos: &str,
        anchor_match: Option<&str>,
        raw: bool,
        text: &str,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let rel = self
            .store
            .resolve_rel_path(path)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        let buf = staged.get_mut(&rel).expect("preloaded");
        let (is_after, anchor_line) =
            parse_pos(pos).map_err(|err| (3, format!("{err}\n"), None))?;
        let (insert_at, shift, anchor_indent) =
            if buf.lines.is_empty() && anchor_line == 1 && anchor_match.is_none() {
                (1usize, 0isize, None)
            } else {
                let (rebased_line, _, shift) =
                    buf.rebase_span(version, anchor_line, anchor_line)
                        .map_err(|conflict| format_conflict(&rel, conflict))?;
                if let Some(expected) = anchor_match {
                    buf.verify_line_match(rebased_line, expected)
                        .map_err(|conflict| format_conflict(&rel, conflict))?;
                }
                let indent = (!raw && !buf.lines.is_empty())
                    .then(|| leading_ws(&buf.lines[rebased_line - 1]).to_string());
                let insert_at = if is_after {
                    rebased_line + 1
                } else {
                    rebased_line
                };
                (insert_at, shift, indent)
            };
        let mut new_lines = split_input_text(text);
        if let Some(indent) = anchor_indent {
            new_lines = apply_indent_if_unindented(new_lines, &indent);
        }
        let new_len = new_lines.len();
        let (_, diff) = buf.apply_splice(insert_at, 0, new_lines, actor, tx_id);
        let header = format!(
            "{}@v{} (inserted {new_len} lines at {insert_at}, rebased {shift:+})",
            rel.display(),
            buf.version
        );
        let labeled_diff = format!("--- a/{}\n+++ b/{}\n{diff}", rel.display(), rel.display());
        Ok(AppliedOpOutput {
            paths: vec![rel.clone()],
            added: new_len,
            removed: 0,
            output_bytes_saved: 0,
            header,
            diff: labeled_diff,
            inverses: vec![InverseSplice {
                path: rel,
                start: insert_at,
                inserted_len: new_len,
                removed_lines: Vec::new(),
            }],
        })
    }

    fn stage_move(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        path: &str,
        spec: TargetSpec<'_>,
        dest: MoveDest<'_>,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let src_rel = self
            .store
            .resolve_rel_path(path)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        let dst_rel = self
            .store
            .resolve_rel_path(dest.path)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        let (is_after, dst_anchor) =
            parse_pos(dest.pos).map_err(|err| (3, format!("{err}\n"), None))?;

        let (src_start, src_len, moved_lines, src_diff, src_ver) = {
            let src_buf = staged.get_mut(&src_rel).expect("preloaded");
            let (start, end, _) = resolve_target_range(src_buf, spec)?;
            let old_len = end - start + 1;
            let (removed, diff) = src_buf.apply_splice(start, old_len, Vec::new(), actor, tx_id);
            (start, old_len, removed, diff, src_buf.version)
        };

        let (insert_at, dst_diff, dst_ver) = {
            let dst_buf = staged.get_mut(&dst_rel).expect("preloaded");
            let (rebased_dst, _, _) = dst_buf
                .rebase_span(dest.version, dst_anchor, dst_anchor)
                .map_err(|conflict| format_conflict(&dst_rel, conflict))?;
            if let Some(expected) = dest.anchor_match {
                dst_buf
                    .verify_line_match(rebased_dst, expected)
                    .map_err(|conflict| format_conflict(&dst_rel, conflict))?;
            }
            let insert_at = if is_after {
                rebased_dst + 1
            } else {
                rebased_dst
            };
            let (_, diff) = dst_buf.apply_splice(insert_at, 0, moved_lines.clone(), actor, tx_id);
            (insert_at, diff, dst_buf.version)
        };

        let moved_bytes = lines_byte_len(&moved_lines);
        let dest_anchor_bytes = dest.anchor_match.map_or(0, str::len);
        let output_bytes_saved = moved_bytes
            .saturating_mul(2)
            .saturating_sub(spec.anchor_bytes().saturating_add(dest_anchor_bytes));
        let src_disp = src_rel.display();
        let dst_disp = dst_rel.display();
        let header = format!(
            "moved {src_len} lines {src_disp}@v{src_ver} -> {dst_disp}@v{dst_ver}:{insert_at}"
        );
        let labeled_diff = format!(
            "--- a/{src_disp}\n+++ b/{src_disp}\n{src_diff}--- a/{dst_disp}\n+++ b/{dst_disp}\n{dst_diff}"
        );
        Ok(AppliedOpOutput {
            paths: vec![src_rel.clone(), dst_rel.clone()],
            added: src_len,
            removed: src_len,
            output_bytes_saved,
            header,
            diff: labeled_diff,
            inverses: vec![
                InverseSplice {
                    path: src_rel,
                    start: src_start,
                    inserted_len: 0,
                    removed_lines: moved_lines,
                },
                InverseSplice {
                    path: dst_rel,
                    start: insert_at,
                    inserted_len: src_len,
                    removed_lines: Vec::new(),
                },
            ],
        })
    }

    pub fn undo(&mut self, tx_id: Option<u64>, actor: &str) -> (Response, Vec<Event>) {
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

        let target_id = self.tx_log[idx].id;
        let inverses = self.tx_log[idx].inverse_ops.clone();
        for inv in inverses.into_iter().rev() {
            if let Some(buf) = self.buffers.get_mut(&inv.path) {
                buf.apply_splice(
                    inv.start,
                    inv.inserted_len,
                    inv.removed_lines,
                    actor,
                    target_id,
                );
            }
        }
        self.tx_log[idx].status = TxStatus::Reverted;

        (
            Response::ok(format!("REVERTED tx#{target_id}\n")),
            vec![Event::TxReverted {
                tx_id: target_id,
                actor: actor.to_string(),
            }],
        )
    }

    pub fn status(&self, json: bool) -> Response {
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
            "open_buffers": self.buffers.len(),
            "dirty_files": dirty_files,
            "staged_tx_count": staged_count,
            "total_tx_count": self.tx_log.len(),
        });

        if json {
            let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
            return Response::ok_with_data(text, payload);
        }

        let mut out = format!(
            "root: {}  open: {}  dirty: {}  staged_tx: {staged_count}\n",
            self.store.root_display(),
            self.buffers.len(),
            dirty_files.len()
        );
        for (path, ver) in &dirty_files {
            let _ = writeln!(out, "  M {path}@v{ver}");
        }
        Response::ok_with_data(out, payload)
    }

    pub fn log(&self, limit: usize, json: bool, by: Option<&str>) -> Response {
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
            let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
            return Response::ok_with_data(text, payload);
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

    pub fn agents(&self, json: bool) -> Response {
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
            let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
            return Response::ok_with_data(text, payload);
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

    pub fn diff(&self, path: Option<&str>, tx_id: Option<u64>, by: Option<&str>) -> Response {
        if let Some(id) = tx_id {
            return match self.tx_log.iter().find(|tx| tx.id == id) {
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
                if let Some(ref rel) = target_rel {
                    if !tx.files.contains(rel) {
                        continue;
                    }
                    let filtered = filter_diff_for_path(&tx.diff, rel);
                    if !filtered.is_empty() {
                        let _ = writeln!(out, "# tx#{} {} - {}", tx.id, tx.actor, tx.intent);
                        out.push_str(&filtered);
                    }
                } else {
                    let _ = writeln!(out, "# tx#{} {} - {}", tx.id, tx.actor, tx.intent);
                    out.push_str(&tx.diff);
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
                Some(buf) => Response::ok(buf.full_unified_diff()),
                None => Response::ok(""),
            };
        }

        let mut paths: Vec<&PathBuf> = self.buffers.keys().collect();
        paths.sort();
        let mut out = String::new();
        for buf_path in paths {
            out.push_str(&self.buffers[buf_path].full_unified_diff());
        }
        Response::ok(out)
    }

    fn check_targets_fresh(&self, targets: &[PathBuf]) -> Result<(), Response> {
        for rel in targets {
            let Some(buf) = self.buffers.get(rel) else {
                continue;
            };
            if !buf.is_dirty() {
                continue;
            }
            match self.store.read_bytes(rel) {
                Ok(disk_bytes) => {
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

    pub fn commit(&mut self, paths: &[String], actor: &str) -> (Response, Vec<Event>) {
        let targets: Vec<PathBuf> = if paths.is_empty() {
            self.buffers
                .iter()
                .filter(|(_, buf)| buf.is_dirty())
                .map(|(path, _)| path.clone())
                .collect()
        } else {
            let mut out = Vec::new();
            for path in paths {
                match self.store.resolve_rel_path(path) {
                    Ok(rel) => out.push(rel),
                    Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
                }
            }
            out
        };

        if targets.is_empty() {
            return (Response::ok("nothing to commit\n"), vec![]);
        }

        if let Err(stale_resp) = self.check_targets_fresh(&targets) {
            return (stale_resp, vec![]);
        }

        let mut written = Vec::new();
        for rel in targets {
            let Some(buf) = self.buffers.get_mut(&rel) else {
                continue;
            };
            if !buf.is_dirty() {
                continue;
            }
            let bytes = buf.to_bytes();
            if let Err(err) = self.store.write_atomic(&rel, &bytes) {
                return (Response::err(3, format!("{err}\n")), vec![]);
            }
            buf.disk_hash = sha256_hex(&bytes);
            buf.base_lines = buf.lines.clone();
            written.push(rel.display().to_string());
        }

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

        let out = format!(
            "COMMITTED {} files: {}\n",
            written.len(),
            written.join(", ")
        );
        (
            Response::ok(out),
            vec![Event::Committed {
                files: written,
                tx_ids: committed_tx_ids,
                actor: actor.to_string(),
            }],
        )
    }

    pub fn export_tar(&self, out_path: &str, by: Option<&str>) -> Response {
        let rel = match self.store.resolve_rel_path(out_path) {
            Ok(path) => path,
            Err(err) => return Response::err(3, format!("{err}\n")),
        };
        let staged: Vec<&TxRecord> = self
            .tx_log
            .iter()
            .filter(|tx| tx.status == TxStatus::Staged && by.is_none_or(|actor| tx.actor == actor))
            .collect();
        if staged.is_empty() {
            return Response::err(3, "no staged transactions to export\n");
        }
        let enc = GzEncoder::new(Vec::new(), Compression::default());
        let mut tar = tar::Builder::new(enc);

        for (idx, tx) in staged.iter().enumerate() {
            let (name, content) = format_patch_entry(idx + 1, staged.len(), tx);
            let bytes = content.as_bytes();
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            if let Err(err) = tar.append_data(&mut header, name, bytes) {
                return Response::err(3, format!("tar append failed: {err}\n"));
            }
        }

        let archive_bytes = match tar.into_inner().and_then(|mut gzip| {
            gzip.flush()?;
            gzip.finish()
        }) {
            Ok(bytes) => bytes,
            Err(err) => return Response::err(3, format!("tar finalize failed: {err}\n")),
        };

        if let Err(err) = self.store.write_atomic(&rel, &archive_bytes) {
            return Response::err(3, format!("cannot write {out_path}: {err}\n"));
        }

        Response::ok(format!("EXPORTED {} patches -> {out_path}\n", staged.len()))
    }

    pub fn reload(&mut self, paths: &[String]) -> (Response, Vec<Event>) {
        let targets: Vec<PathBuf> = if paths.is_empty() {
            self.buffers.keys().cloned().collect()
        } else {
            let mut out = Vec::new();
            for path in paths {
                match self.store.resolve_rel_path(path) {
                    Ok(rel) => out.push(rel),
                    Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
                }
            }
            out
        };

        let mut reloaded = 0usize;
        let mut events = Vec::new();
        for rel in targets {
            if let Ok(bytes) = self.store.read_bytes(&rel)
                && let Ok(buf) = Buffer::from_bytes(rel.clone(), &bytes)
            {
                self.buffers.insert(rel.clone(), buf);
                for tx in &mut self.tx_log {
                    if tx.status == TxStatus::Staged && tx.files.contains(&rel) {
                        tx.status = TxStatus::Reverted;
                        events.push(Event::TxReverted {
                            tx_id: tx.id,
                            actor: "reload".into(),
                        });
                    }
                }
                reloaded += 1;
            }
        }
        (
            Response::ok(format!("RELOADED {reloaded} buffers from disk\n")),
            events,
        )
    }

    pub fn stats(&mut self, json: bool, by: Option<&str>, reset: bool) -> (Response, Vec<Event>) {
        if reset {
            self.metrics.reset();
            let summary = self.metrics.summary(by);
            let payload = serde_json::to_value(&summary).unwrap_or(serde_json::Value::Null);
            let events = vec![Event::StatsUpdated {
                stats: self.metrics.summary(None),
            }];
            if json {
                let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
                return (Response::ok_with_data(text, payload), events);
            }
            return (Response::ok_with_data("stats reset\n", payload), events);
        }

        let summary = self.metrics.summary(by);
        let payload = serde_json::to_value(&summary).unwrap_or(serde_json::Value::Null);
        if json {
            let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
            return (Response::ok_with_data(text, payload), vec![]);
        }

        let mut out = format!(
            "tokens saved (est. bytes/4): {} total ({} in, {} out)\nops: {} peeks, {} finds, {} edits\n",
            summary.est_total_tokens_saved,
            summary.est_input_tokens_saved,
            summary.est_output_tokens_saved,
            summary.totals.peeks,
            summary.totals.finds,
            summary.totals.edits,
        );
        if by.is_none() && !summary.by_actor.is_empty() {
            for (actor, totals) in &summary.by_actor {
                let _ = writeln!(
                    out,
                    "  {actor}  tokens:{} ({} in, {} out)  ops: {}p/{}f/{}e",
                    totals.est_total_tokens_saved(),
                    totals.est_input_tokens_saved(),
                    totals.est_output_tokens_saved(),
                    totals.peeks,
                    totals.finds,
                    totals.edits,
                );
            }
        }
        (Response::ok_with_data(out, payload), vec![])
    }
}

#[derive(Debug, Default, Serialize)]
struct AgentStats {
    tx_count: usize,
    staged_count: usize,
    added: usize,
    removed: usize,
    files: BTreeSet<String>,
}

type OpErr = (i32, String, Option<String>);

#[derive(Default)]
struct BatchAccumulator {
    added: usize,
    removed: usize,
    output_bytes_saved: usize,
    touched_files: BTreeSet<PathBuf>,
    inverse_ops: Vec<InverseSplice>,
    summary_lines: Vec<String>,
    combined_diff: String,
}

struct AppliedOpOutput {
    paths: Vec<PathBuf>,
    added: usize,
    removed: usize,
    output_bytes_saved: usize,
    header: String,
    diff: String,
    inverses: Vec<InverseSplice>,
}

#[derive(Clone, Copy)]
struct TargetSpec<'a> {
    version: u64,
    start: Option<usize>,
    end: Option<usize>,
    start_match: Option<&'a str>,
    end_match: Option<&'a str>,
    block: Option<&'a str>,
    block_match: Option<&'a str>,
}

impl<'a> TargetSpec<'a> {
    fn from_op(op: &'a EditOp) -> Self {
        match op {
            EditOp::Replace {
                version,
                start,
                end,
                start_match,
                end_match,
                block,
                r#match,
                ..
            }
            | EditOp::Delete {
                version,
                start,
                end,
                start_match,
                end_match,
                block,
                r#match,
                ..
            }
            | EditOp::Move {
                version,
                start,
                end,
                start_match,
                end_match,
                block,
                r#match,
                ..
            } => Self {
                version: *version,
                start: *start,
                end: *end,
                start_match: start_match.as_deref(),
                end_match: end_match.as_deref(),
                block: block.as_deref(),
                block_match: r#match.as_deref(),
            },
            EditOp::Insert { .. } => unreachable!("Insert does not use TargetSpec"),
        }
    }

    fn anchor_bytes(&self) -> usize {
        self.start_match.map_or(0, str::len)
            + self.end_match.map_or(0, str::len)
            + self.block_match.map_or(0, str::len)
    }
}

fn lines_byte_len(lines: &[String]) -> usize {
    lines.iter().map(|line| line.len() + 1).sum()
}

#[derive(Clone, Copy)]
struct MoveDest<'a> {
    path: &'a str,
    version: u64,
    pos: &'a str,
    anchor_match: Option<&'a str>,
}

fn slugify(raw: &str, fallback: &str, max_len: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(max_len)
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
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

fn scan_lines<Lines>(
    rel: &Path,
    version: u64,
    lines: Lines,
    regex: &Regex,
    max: usize,
    hits: &mut Vec<String>,
) -> bool
where
    Lines: IntoIterator,
    Lines::Item: AsRef<str>,
{
    for (idx, line) in lines.into_iter().enumerate() {
        let line = line.as_ref();
        if regex.is_match(line) {
            if hits.len() == max {
                return true;
            }
            hits.push(format!(
                "{}@v{}:{}  {line}\n",
                rel.display(),
                version,
                idx + 1
            ));
        }
    }
    false
}

fn filter_diff_for_path(diff: &str, rel: &Path) -> String {
    let target_header = format!("--- a/{}\n", rel.display());
    let mut out = String::new();
    let mut keep = false;
    for line in diff.split_inclusive('\n') {
        if line.starts_with("--- a/") {
            keep = line == target_header;
        }
        if keep {
            out.push_str(line);
        }
    }
    out
}

fn format_patch_entry(num: usize, total: usize, tx: &TxRecord) -> (String, String) {
    let actor_slug = slugify(&tx.actor, "agent", 32);
    let intent_slug = slugify(&tx.intent, "edit", 40);
    let name = format!("{num:04}-tx{}-{actor_slug}-{intent_slug}.patch", tx.id);
    let subject = if tx.intent.is_empty() {
        "tx edit".to_string()
    } else {
        tx.intent.replace(['\r', '\n'], " ")
    };
    let content = format!(
        "From: {} <tx@local>\nSubject: [PATCH {num:04}/{total}] {subject}\n\n{}",
        tx.actor, tx.diff
    );
    (name, content)
}

fn resolve_target_range(
    buf: &Buffer,
    spec: TargetSpec<'_>,
) -> Result<(usize, usize, isize), OpErr> {
    if let Some(block_spec) = spec.block {
        let (kind, line) =
            BlockKind::parse_spec(block_spec).map_err(|err| (3, format!("{err}\n"), None))?;
        let (rebased_line, _, shift) = buf
            .rebase_span(spec.version, line, line)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
        if let Some(expected) = spec.block_match {
            buf.verify_line_match(rebased_line, expected)
                .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
        }
        let (start, end) = select_block(&buf.lines, rebased_line, kind)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        buf.check_overlap_since(spec.version, start, end)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
        return Ok((start, end, shift));
    }

    let start = spec
        .start
        .ok_or_else(|| (3, "missing start line or --block\n".to_string(), None))?;
    let end = spec.end.unwrap_or(start);
    let (rebased_start, rebased_end, shift) = buf
        .rebase_span(spec.version, start, end)
        .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    if let Some(expected_start) = spec.start_match {
        buf.verify_line_match(rebased_start, expected_start)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    }
    if let Some(expected_end) = spec.end_match {
        buf.verify_line_match(rebased_end, expected_end)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    }
    Ok((rebased_start, rebased_end, shift))
}

fn format_conflict(rel: &Path, conflict: ConflictError) -> OpErr {
    let touched = match conflict.touched_by {
        Some((id, actor)) => format!(" (tx#{id} {actor})"),
        None => String::new(),
    };
    let msg = format!(
        "CONFLICT {}@v{}{touched}: {}\n{}",
        rel.display(),
        conflict.current_version,
        conflict.reason,
        conflict.viewport
    );
    (2, msg, Some(rel.display().to_string()))
}

fn parse_pos(pos: &str) -> Result<(bool, usize), String> {
    let (side, line_str) = pos.split_once(':').ok_or_else(|| {
        format!("invalid position '{pos}', expected before:<line> or after:<line>")
    })?;
    let is_after = match side {
        "before" => false,
        "after" => true,
        _ => {
            return Err(format!(
                "invalid position side '{side}', expected before or after"
            ));
        }
    };
    let line: usize = line_str
        .parse()
        .map_err(|_| format!("invalid line number '{line_str}'"))?;
    if line == 0 {
        return Err("line numbers are 1-based".into());
    }
    Ok((is_after, line))
}

fn split_input_text(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    trimmed
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect()
}

fn leading_ws(line: &str) -> &str {
    let trimmed = line.trim_start_matches([' ', '\t']);
    &line[..line.len() - trimmed.len()]
}

fn apply_indent_if_unindented(lines: Vec<String>, indent: &str) -> Vec<String> {
    if indent.is_empty() {
        return lines;
    }
    if let Some(first) = lines.iter().find(|line| !line.trim().is_empty())
        && !leading_ws(first).is_empty()
    {
        return lines;
    }
    lines
        .into_iter()
        .map(|line| {
            if line.trim().is_empty() {
                line
            } else {
                format!("{indent}{line}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type MemDisk = Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>;

    /// Pure in-memory `FileStore` for fast, zero-disk tests.
    struct MemFileStore {
        files: MemDisk,
    }

    impl MemFileStore {
        fn with_files(entries: &[(&str, &str)]) -> (Self, MemDisk) {
            let mut map = BTreeMap::new();
            for (path, content) in entries {
                map.insert(PathBuf::from(path), content.as_bytes().to_vec());
            }
            let shared = Arc::new(Mutex::new(map));
            (
                Self {
                    files: Arc::clone(&shared),
                },
                shared,
            )
        }
    }

    impl FileStore for MemFileStore {
        fn root_display(&self) -> String {
            "/mem".into()
        }

        fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
            if raw.contains("..") {
                return Err(format!("path '{raw}' escapes workspace root"));
            }
            Ok(PathBuf::from(raw.trim_start_matches('/')))
        }

        fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
            self.files
                .lock()
                .unwrap()
                .get(rel)
                .cloned()
                .ok_or_else(|| format!("missing {}", rel.display()))
        }

        fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
            self.files
                .lock()
                .unwrap()
                .insert(rel.to_path_buf(), bytes.to_vec());
            Ok(())
        }

        fn list_files(&self, _search_roots: &[PathBuf]) -> Vec<PathBuf> {
            self.files.lock().unwrap().keys().cloned().collect()
        }
    }

    #[test]
    fn concurrent_100_agents_non_overlapping_rebase_cleanly() {
        let content = (1..=100)
            .map(|idx| format!("item_{idx} = {idx}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let (store, _) = MemFileStore::with_files(&[("data.py", &content)]);
        let mut ws = Workspace::new(store);

        let _ = ws.peek("data.py", Some(1), Some(100), None, "init");

        for idx in 1..=100 {
            let op = EditOp::Replace {
                path: "data.py".into(),
                version: 1,
                start: Some(idx),
                end: Some(idx),
                start_match: Some(format!("item_{idx} =")),
                end_match: Some(format!("item_{idx} =")),
                block: None,
                r#match: None,
                text: format!("# updated by agent-{idx}\nitem_{idx} = {}", idx * 10),
            };
            let (resp, _) = ws.apply_batch(&[op], &format!("agent-{idx}"), "update");
            assert_eq!(resp.exit_code, 0, "agent-{idx} failed: {}", resp.output);
        }

        let buf = &ws.buffers[Path::new("data.py")];
        assert_eq!(buf.lines.len(), 200);
        assert_eq!(buf.version, 101);
        assert_eq!(buf.lines[0], "# updated by agent-1");
        assert_eq!(buf.lines[199], "item_100 = 1000");
    }

    #[test]
    fn atomic_batch_rolls_back_on_second_op_conflict() {
        let (store, _) =
            MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "alpha\nbeta\n")]);
        let mut ws = Workspace::new(store);
        let ops = vec![
            EditOp::Replace {
                path: "a.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("one".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "ONE".into(),
            },
            EditOp::Replace {
                path: "b.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("WRONG_CHECKSUM".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "ALPHA".into(),
            },
        ];
        let (resp, _) = ws.apply_batch(&ops, "agent-1", "bad batch");
        assert_eq!(resp.exit_code, 2);
        assert_eq!(ws.buffers[Path::new("a.txt")].lines[0], "one");
    }

    #[test]
    fn undo_and_commit_preserve_disk_boundary() {
        let (store, disk) = MemFileStore::with_files(&[("app.py", "def f():\n    return 1\n")]);
        let mut ws = Workspace::new(store);
        let op = EditOp::Replace {
            path: "app.py".into(),
            version: 1,
            start: None,
            end: None,
            start_match: None,
            end_match: None,
            block: Some("indent:1".into()),
            r#match: Some("def f():".into()),
            text: "def f():\n    return 2".into(),
        };
        let (resp, _) = ws.apply_batch(&[op], "agent-1", "return 2");
        assert_eq!(resp.exit_code, 0);

        assert_eq!(
            disk.lock().unwrap()[Path::new("app.py")],
            b"def f():\n    return 1\n"
        );

        let (undo_resp, _) = ws.undo(None, "human");
        assert_eq!(undo_resp.exit_code, 0);
        assert_eq!(ws.buffers[Path::new("app.py")].lines[1], "    return 1");
    }

    #[test]
    fn filter_log_diff_and_agents_by_actor() {
        let (store, _) = MemFileStore::with_files(&[("main.py", "a = 1\nb = 2\n")]);
        let mut ws = Workspace::new(store);

        let op_a = EditOp::Replace {
            path: "main.py".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("a = 1".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "a = 10".into(),
        };
        let op_b = EditOp::Replace {
            path: "main.py".into(),
            version: 1,
            start: Some(2),
            end: Some(2),
            start_match: Some("b = 2".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "b = 20".into(),
        };
        assert_eq!(
            ws.apply_batch(&[op_a], "agent-a", "change a").0.exit_code,
            0
        );
        assert_eq!(
            ws.apply_batch(&[op_b], "agent-b", "change b").0.exit_code,
            0
        );

        let agents_resp = ws.agents(false);
        assert!(agents_resp.output.contains("agent-a"));
        assert!(agents_resp.output.contains("agent-b"));

        let diff_a = ws.diff(None, None, Some("agent-a"));
        assert!(diff_a.output.contains("+a = 10"));
        assert!(!diff_a.output.contains("+b = 20"));

        let log_b = ws.log(10, false, Some("agent-b"));
        assert!(log_b.output.contains("change b"));
        assert!(!log_b.output.contains("change a"));

        let log_missing = ws.log(10, false, Some("agent-z"));
        assert!(log_missing.output.contains("no transactions"));
    }

    #[test]
    fn partial_commit_leaves_other_staged_tx_staged() {
        let (store, disk) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "alpha\n")]);
        let mut ws = Workspace::new(store);
        let op_a = EditOp::Replace {
            path: "a.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("one".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "ONE".into(),
        };
        let op_b = EditOp::Replace {
            path: "b.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("alpha".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "ALPHA".into(),
        };
        assert_eq!(ws.apply_batch(&[op_a], "agent-a", "edit a").0.exit_code, 0);
        assert_eq!(ws.apply_batch(&[op_b], "agent-b", "edit b").0.exit_code, 0);

        let (commit_resp, _) = ws.commit(&["a.txt".into()], "human");
        assert_eq!(commit_resp.exit_code, 0);
        assert_eq!(ws.tx_log[0].status, TxStatus::Committed);
        assert_eq!(ws.tx_log[1].status, TxStatus::Staged);
        assert_eq!(disk.lock().unwrap()[Path::new("a.txt")], b"ONE\n");
        assert_eq!(disk.lock().unwrap()[Path::new("b.txt")], b"alpha\n");
    }

    #[test]
    fn commit_aborts_with_stale_when_disk_changed_externally() {
        let (store, disk) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "alpha\n")]);
        let mut ws = Workspace::new(store);
        let ops = vec![
            EditOp::Replace {
                path: "a.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("one".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "ONE".into(),
            },
            EditOp::Replace {
                path: "b.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("alpha".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "ALPHA".into(),
            },
        ];
        assert_eq!(ws.apply_batch(&ops, "agent-a", "edit both").0.exit_code, 0);

        disk.lock()
            .unwrap()
            .insert(PathBuf::from("b.txt"), b"external\n".to_vec());

        let (commit_resp, _) = ws.commit(&["a.txt".into(), "b.txt".into()], "human");
        assert_eq!(commit_resp.exit_code, 4);
        assert!(commit_resp.output.contains("STALE b.txt"));
        assert_eq!(disk.lock().unwrap()[Path::new("a.txt")], b"one\n");
        assert_eq!(disk.lock().unwrap()[Path::new("b.txt")], b"external\n");
        assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
    }

    #[test]
    fn reload_invalidates_staged_txs_for_reloaded_file() {
        let (store, disk) = MemFileStore::with_files(&[("notes.txt", "line1\nline2\n")]);
        let mut ws = Workspace::new(store);
        let op = EditOp::Replace {
            path: "notes.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("line1".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "edited".into(),
        };
        assert_eq!(ws.apply_batch(&[op], "agent-a", "edit").0.exit_code, 0);

        disk.lock()
            .unwrap()
            .insert(PathBuf::from("notes.txt"), b"fresh\n".to_vec());
        let (reload_resp, reload_events) = ws.reload(&["notes.txt".into()]);
        assert_eq!(reload_resp.exit_code, 0);
        assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
        assert!(matches!(
            reload_events.as_slice(),
            [Event::TxReverted { tx_id: 1, .. }]
        ));

        let (undo_resp, _) = ws.undo(None, "human");
        assert_eq!(undo_resp.exit_code, 3);
        assert_eq!(ws.buffers[Path::new("notes.txt")].lines, vec!["fresh"]);
    }

    #[test]
    fn export_tar_rejects_path_escape() {
        let (store, disk) = MemFileStore::with_files(&[("file.txt", "hello\n")]);
        let mut ws = Workspace::new(store);
        let op = EditOp::Replace {
            path: "file.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("hello".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "world".into(),
        };
        assert_eq!(ws.apply_batch(&[op], "agent-a", "edit").0.exit_code, 0);

        let bad_resp = ws.export_tar("../escape.tar.gz", None);
        assert_eq!(bad_resp.exit_code, 3);
        assert!(bad_resp.output.contains("escapes workspace root"));

        let ok_resp = ws.export_tar("patches.tar.gz", None);
        assert_eq!(ok_resp.exit_code, 0);
        assert_ne!(disk.lock().unwrap()[Path::new("patches.tar.gz")].len(), 0);
    }

    #[test]
    fn insert_into_empty_file_succeeds() {
        let (store, _) = MemFileStore::with_files(&[("empty.txt", "")]);
        let mut ws = Workspace::new(store);
        let op = EditOp::Insert {
            path: "empty.txt".into(),
            version: 1,
            pos: "before:1".into(),
            r#match: None,
            raw: false,
            text: "first line\nsecond line".into(),
        };
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "populate empty");
        assert_eq!(resp.exit_code, 0, "insert failed: {}", resp.output);
        assert_eq!(
            ws.buffers[Path::new("empty.txt")].lines,
            vec!["first line", "second line"]
        );
    }

    #[test]
    fn stats_tracks_peek_and_find_savings() {
        let content = (1..=50)
            .map(|idx| format!("line_{idx:02} = 'some payload text for line {idx:02}'"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let (store, _) = MemFileStore::with_files(&[("big.py", &content)]);
        let mut ws = Workspace::new(store);

        let (find_resp, find_events) = ws.find("line_10", &[], 20, "agent-a");
        assert_eq!(find_resp.exit_code, 0);
        assert!(matches!(
            find_events.as_slice(),
            [Event::StatsUpdated { .. }]
        ));

        let (peek_resp, peek_events) = ws.peek("big.py", Some(10), Some(12), None, "agent-a");
        assert_eq!(peek_resp.exit_code, 0);
        assert!(matches!(
            peek_events.as_slice(),
            [Event::Focus { .. }, Event::StatsUpdated { .. }]
        ));

        let summary = ws.metrics.summary(None);
        assert_eq!(summary.totals.finds, 1);
        assert_eq!(summary.totals.peeks, 1);
        assert_eq!(summary.totals.peek_full_file_bytes, content.len() as u64);
        assert_eq!(
            summary.totals.peek_bytes_returned,
            peek_resp.output.len() as u64
        );
        assert_eq!(
            summary.totals.input_bytes_saved,
            (content.len() - peek_resp.output.len()) as u64
        );
        assert!(summary.est_input_tokens_saved > 0);
    }

    #[test]
    fn stats_tracks_replace_and_delete_savings() {
        let (store, _) = MemFileStore::with_files(&[(
            "src.txt",
            "alpha line with plenty of text\nbeta line with plenty of text\n",
        )]);
        let mut ws = Workspace::new(store);

        // Replace line 1 (31 bytes including '\n') with 5-byte start_match -> saves 26 bytes.
        let replace_op = EditOp::Replace {
            path: "src.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("alpha".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "ALPHA".into(),
        };
        let (resp, events) = ws.apply_batch(&[replace_op], "agent-a", "replace");
        assert_eq!(resp.exit_code, 0);
        assert!(matches!(
            events.as_slice(),
            [Event::TxApplied { .. }, Event::StatsUpdated { .. }]
        ));
        assert_eq!(ws.metrics.summary(None).totals.output_bytes_saved, 26);

        // Delete line 2 (30 bytes including '\n') with 4-byte start_match -> saves 26 bytes.
        let delete_op = EditOp::Delete {
            path: "src.txt".into(),
            version: 2,
            start: Some(2),
            end: Some(2),
            start_match: Some("beta".into()),
            end_match: None,
            block: None,
            r#match: None,
        };
        assert_eq!(
            ws.apply_batch(&[delete_op], "agent-a", "delete")
                .0
                .exit_code,
            0
        );
        assert_eq!(ws.metrics.summary(None).totals.output_bytes_saved, 52);
    }

    #[test]
    fn stats_tracks_move_and_insert_savings() {
        let (store, _) = MemFileStore::with_files(&[
            ("src.txt", "gamma line with plenty of text\n"),
            ("dst.txt", "target anchor line\n"),
        ]);
        let mut ws = Workspace::new(store);

        // Move line 1 ("gamma line with plenty of text\n", 31 bytes) with 5-byte src match
        // and 6-byte dest match -> saves 31*2 - (5+6) = 51 bytes.
        let move_op = EditOp::Move {
            path: "src.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("gamma".into()),
            end_match: None,
            block: None,
            r#match: None,
            to_path: "dst.txt".into(),
            to_version: 1,
            to_pos: "after:1".into(),
            to_match: Some("target".into()),
        };
        assert_eq!(ws.apply_batch(&[move_op], "agent-b", "move").0.exit_code, 0);
        assert_eq!(
            ws.metrics
                .summary(Some("agent-b"))
                .totals
                .output_bytes_saved,
            51
        );

        // Insert saves 0 bytes.
        let insert_op = EditOp::Insert {
            path: "dst.txt".into(),
            version: 2,
            pos: "after:1".into(),
            r#match: Some("target".into()),
            raw: false,
            text: "inserted".into(),
        };
        assert_eq!(
            ws.apply_batch(&[insert_op], "agent-b", "insert")
                .0
                .exit_code,
            0
        );
        assert_eq!(
            ws.metrics
                .summary(Some("agent-b"))
                .totals
                .output_bytes_saved,
            51
        );
        assert_eq!(ws.metrics.summary(Some("agent-b")).totals.edits, 2);
    }

    #[test]
    fn failed_batch_does_not_mutate_metrics() {
        let (store, _) =
            MemFileStore::with_files(&[("a.txt", "one long line\n"), ("b.txt", "two long line\n")]);
        let mut ws = Workspace::new(store);
        let ops = vec![
            EditOp::Replace {
                path: "a.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("one".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "ONE".into(),
            },
            EditOp::Replace {
                path: "b.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("MISMATCH".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "TWO".into(),
            },
        ];
        let (resp, _) = ws.apply_batch(&ops, "agent-a", "should fail");
        assert_eq!(resp.exit_code, 2);
        let summary = ws.metrics.summary(None);
        assert_eq!(summary.totals.edits, 0);
        assert_eq!(summary.totals.output_bytes_saved, 0);
        assert!(summary.by_actor.is_empty());
    }

    #[test]
    fn stats_supports_by_actor_json_and_reset() {
        let (store, _) =
            MemFileStore::with_files(&[("file.txt", "first long line\nsecond long line\n")]);
        let mut ws = Workspace::new(store);

        let _ = ws.find("first", &[], 10, "agent-a");
        let _ = ws.find("second", &[], 10, "agent-b");

        let (human_resp, human_events) = ws.stats(false, None, false);
        assert_eq!(human_resp.exit_code, 0);
        assert!(human_events.is_empty());
        assert!(human_resp.output.contains("est. bytes/4"));
        assert!(human_resp.output.contains("agent-a"));
        assert!(human_resp.output.contains("agent-b"));

        let (by_a_resp, _) = ws.stats(false, Some("agent-a"), false);
        assert_eq!(by_a_resp.exit_code, 0);
        assert!(by_a_resp.output.contains("1 finds"));
        assert!(!by_a_resp.output.contains("agent-b"));

        let (json_resp, _) = ws.stats(true, Some("agent-a"), false);
        assert_eq!(json_resp.exit_code, 0);
        let parsed: serde_json::Value = serde_json::from_str(&json_resp.output).unwrap();
        assert_eq!(parsed["totals"]["finds"], 1);

        let (reset_resp, reset_events) = ws.stats(false, None, true);
        assert_eq!(reset_resp.exit_code, 0);
        assert_eq!(reset_resp.output, "stats reset\n");
        assert!(matches!(
            reset_events.as_slice(),
            [Event::StatsUpdated { .. }]
        ));
        assert_eq!(ws.metrics.summary(None).totals.finds, 0);
    }

    #[test]
    fn peek_rejects_out_of_bounds_zero_and_inverted_ranges() {
        let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n")]);
        let mut ws = Workspace::new(store);

        let (zero_start, _) = ws.peek("a.txt", Some(0), Some(1), None, "agent-a");
        assert_eq!(zero_start.exit_code, 3);
        assert!(zero_start.output.contains("1-based"));

        let (zero_end, _) = ws.peek("a.txt", Some(1), Some(0), None, "agent-a");
        assert_eq!(zero_end.exit_code, 3);
        assert!(zero_end.output.contains("1-based"));

        let (oob_resp, _) = ws.peek("a.txt", Some(5), None, None, "agent-a");
        assert_eq!(oob_resp.exit_code, 3);
        assert!(oob_resp.output.contains("out of bounds"));

        let (inv_resp, _) = ws.peek("a.txt", Some(2), Some(1), None, "agent-a");
        assert_eq!(inv_resp.exit_code, 3);
        assert!(inv_resp.output.contains("invalid line range"));
    }

    #[test]
    fn block_replace_conflicts_when_interior_line_changed() {
        let source = "fn compute() {\n    let first = 1;\n    let second = 2;\n}\n";
        let (store, _) = MemFileStore::with_files(&[("lib.rs", source)]);
        let mut ws = Workspace::new(store);

        let agent_b_op = EditOp::Replace {
            path: "lib.rs".into(),
            version: 1,
            start: Some(3),
            end: Some(3),
            start_match: Some("let second = 2;".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "    let second = 20;".into(),
        };
        assert_eq!(
            ws.apply_batch(&[agent_b_op], "agent-b", "update interior")
                .0
                .exit_code,
            0
        );

        let block_replace_op = EditOp::Replace {
            path: "lib.rs".into(),
            version: 1,
            start: None,
            end: None,
            start_match: None,
            end_match: None,
            block: Some("brace:1".into()),
            r#match: Some("fn compute()".into()),
            text: "fn compute() {\n    let replaced = 0;\n}".into(),
        };
        let (resp, _) = ws.apply_batch(&[block_replace_op], "agent-a", "replace block");
        assert_eq!(resp.exit_code, 2);
        assert!(resp.output.contains("CONFLICT"));
    }

    #[test]
    fn externally_deleted_dirty_file_returns_stale() {
        let (store, disk) = MemFileStore::with_files(&[("app.txt", "hello\n")]);
        let mut ws = Workspace::new(store);
        let op = EditOp::Replace {
            path: "app.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("hello".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "world".into(),
        };
        assert_eq!(ws.apply_batch(&[op], "agent-a", "edit").0.exit_code, 0);

        disk.lock().unwrap().remove(Path::new("app.txt"));

        let (commit_resp, _) = ws.commit(&["app.txt".into()], "human");
        assert_eq!(commit_resp.exit_code, 4);
        assert!(commit_resp.output.contains("STALE app.txt"));

        let load_err = ws.ensure_loaded(Path::new("app.txt")).unwrap_err();
        assert_eq!(load_err.0, 4);
        assert!(load_err.1.contains("STALE app.txt"));
    }

    #[test]
    fn diff_by_actor_filters_to_requested_path_and_rejects_invalid_path() {
        let (store, _) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "alpha\n")]);
        let mut ws = Workspace::new(store);
        let ops = vec![
            EditOp::Replace {
                path: "a.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("one".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "ONE".into(),
            },
            EditOp::Replace {
                path: "b.txt".into(),
                version: 1,
                start: Some(1),
                end: Some(1),
                start_match: Some("alpha".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "ALPHA".into(),
            },
        ];
        assert_eq!(ws.apply_batch(&ops, "agent-a", "edit both").0.exit_code, 0);

        let diff_a = ws.diff(Some("a.txt"), None, Some("agent-a"));
        assert_eq!(diff_a.exit_code, 0);
        assert!(diff_a.output.contains("--- a/a.txt"));
        assert!(diff_a.output.contains("+ONE"));
        assert!(!diff_a.output.contains("--- a/b.txt"));
        assert!(!diff_a.output.contains("+ALPHA"));

        let bad_path = ws.diff(Some("../escape.txt"), None, Some("agent-z"));
        assert_eq!(bad_path.exit_code, 3);
    }

    #[test]
    fn same_file_move_and_undo_restores_original_buffer() {
        let (store, _) = MemFileStore::with_files(&[("list.txt", "one\ntwo\nthree\nfour\n")]);
        let mut ws = Workspace::new(store);
        let move_op = EditOp::Move {
            path: "list.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("one".into()),
            end_match: None,
            block: None,
            r#match: None,
            to_path: "list.txt".into(),
            to_version: 1,
            to_pos: "after:3".into(),
            to_match: Some("three".into()),
        };
        assert_eq!(
            ws.apply_batch(&[move_op], "agent-a", "reorder").0.exit_code,
            0
        );
        assert_eq!(
            ws.buffers[Path::new("list.txt")].lines,
            vec!["two", "three", "one", "four"]
        );

        let (undo_resp, _) = ws.undo(None, "human");
        assert_eq!(undo_resp.exit_code, 0);
        assert_eq!(
            ws.buffers[Path::new("list.txt")].lines,
            vec!["one", "two", "three", "four"]
        );
    }

    #[test]
    fn out_of_order_undo_rejected_and_leaves_buffers_untouched() {
        let (store, _) = MemFileStore::with_files(&[("notes.txt", "first\nsecond\n")]);
        let mut ws = Workspace::new(store);
        let op_one = EditOp::Replace {
            path: "notes.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("first".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "FIRST".into(),
        };
        let op_two = EditOp::Replace {
            path: "notes.txt".into(),
            version: 2,
            start: Some(2),
            end: Some(2),
            start_match: Some("second".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "SECOND".into(),
        };
        assert_eq!(ws.apply_batch(&[op_one], "agent-a", "tx1").0.exit_code, 0);
        assert_eq!(ws.apply_batch(&[op_two], "agent-b", "tx2").0.exit_code, 0);

        let (undo_resp, _) = ws.undo(Some(1), "human");
        assert_eq!(undo_resp.exit_code, 3);
        assert_eq!(
            ws.buffers[Path::new("notes.txt")].lines,
            vec!["FIRST", "SECOND"]
        );
        assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
        assert_eq!(ws.tx_log[1].status, TxStatus::Staged);
    }

    #[test]
    fn export_tar_sanitizes_filenames_and_writes_valid_patches() {
        use std::io::Read as _;

        let (store, disk) = MemFileStore::with_files(&[("file.txt", "hello\n")]);
        let mut ws = Workspace::new(store);
        let op = EditOp::Replace {
            path: "file.txt".into(),
            version: 1,
            start: Some(1),
            end: Some(1),
            start_match: Some("hello".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "world".into(),
        };
        assert_eq!(
            ws.apply_batch(&[op], "../team/bot", "fix\nheader")
                .0
                .exit_code,
            0
        );

        let resp = ws.export_tar("out.tar.gz", None);
        assert_eq!(resp.exit_code, 0);

        let archive_bytes = disk.lock().unwrap()[Path::new("out.tar.gz")].clone();
        let decoder = flate2::read::GzDecoder::new(archive_bytes.as_slice());
        let mut archive = tar::Archive::new(decoder);
        let mut entries = Vec::new();
        for entry_res in archive.entries().unwrap() {
            let mut entry = entry_res.unwrap();
            let path = entry.path().unwrap().display().to_string();
            let mut content = String::new();
            entry.read_to_string(&mut content).unwrap();
            entries.push((path, content));
        }

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "0001-tx1-team-bot-fix-header.patch");
        assert!(!entries[0].0.contains(".."));
        assert!(!entries[0].0.contains('/'));
        assert!(
            entries[0]
                .1
                .contains("Subject: [PATCH 0001/1] fix header\n")
        );
        assert!(entries[0].1.contains("+world\n"));
    }
}
