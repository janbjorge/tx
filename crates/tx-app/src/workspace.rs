use crate::store::FileStore;
use flate2::Compression;
use flate2::write::GzEncoder;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use tx_domain::block::{BlockKind, select_block};
use tx_domain::buffer::{Buffer, ConflictError, sha256_hex};
use tx_domain::metrics::MetricsTracker;
use tx_domain::protocol::{EditOp, Event, Response, TxSummary};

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
    pub status: TxStatus,
    pub files: Vec<PathBuf>,
    pub added: usize,
    pub removed: usize,
    pub diff: String,
    pub inverse_ops: Vec<InverseSplice>,
}

#[derive(Debug, Clone)]
pub struct WorkspaceSnapshot {
    pub next_tx_id: u64,
    pub buffers: Vec<Buffer>,
    pub tx_log: Vec<TxRecord>,
    pub metrics: MetricsTracker,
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

    pub fn snapshot(&self) -> WorkspaceSnapshot {
        let mut buffers = Vec::new();
        for buf in self.buffers.values() {
            if buf.is_dirty() || !buf.history.is_empty() {
                buffers.push(buf.clone());
            }
        }
        WorkspaceSnapshot {
            next_tx_id: self.next_tx_id,
            buffers,
            tx_log: self.tx_log.clone(),
            metrics: self.metrics.clone(),
        }
    }

    pub fn restore_snapshot(&mut self, snapshot: WorkspaceSnapshot) {
        self.next_tx_id = snapshot.next_tx_id.max(1);
        self.buffers.clear();
        for buf in snapshot.buffers {
            self.buffers.insert(buf.rel_path.clone(), buf);
        }
        self.tx_log = snapshot.tx_log;
        self.metrics = snapshot.metrics;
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

        let mut out = String::new();
        let mut remaining = max;
        let mut truncated = false;
        for rel in self.store.list_files(&roots) {
            if let Some(buf) = self.buffers.get(&rel) {
                let header = format!("{}@v{}", rel.display(), buf.version);
                if scan_lines(&header, &buf.lines, &re, &mut remaining, &mut out) {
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
            let header = format!("{}@v1", rel.display());
            if scan_lines(&header, text.lines(), &re, &mut remaining, &mut out) {
                truncated = true;
                break;
            }
        }

        if truncated {
            out.push_str("... (more matches truncated; pass --max to see more)\n");
        } else if out.is_empty() {
            out.push_str("0 matches\n");
        }
        self.metrics.record_find(actor, out.len());
        let stats_event = Event::StatsUpdated {
            stats: self.metrics.summary(None),
        };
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
        self.metrics.record_peek(
            actor,
            &rel.display().to_string(),
            full_file_bytes,
            returned_bytes,
        );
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
        full_diff: bool,
    ) -> (Response, Vec<Event>) {
        self.apply_batch_expecting(ops, actor, intent, full_diff, None)
    }

    /// Apply a batch that must also make exactly `expect_subs` regex
    /// substitutions in total across its `sub` ops.
    pub fn apply_batch_expecting(
        &mut self,
        ops: &[EditOp],
        actor: &str,
        intent: &str,
        full_diff: bool,
        expect_subs: Option<usize>,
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
        let acc = match self.stage_ops(&mut staged, ops, actor, tx_id, expect_subs) {
            Ok(acc) => acc,
            Err((code, msg, conflict_path)) => {
                let events = if code == 2 {
                    self.record_rejected_batch(actor, &msg, conflict_path)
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

        let mut out = String::new();
        for (header, view) in acc.summary_lines.iter().zip(&acc.boundary_views) {
            let _ = writeln!(out, "OK tx#{tx_id} {header}");
            if !full_diff {
                out.push_str(view);
            }
        }
        if full_diff {
            out.push_str(&acc.combined_diff);
        }
        self.metrics
            .record_edit(actor, acc.output_bytes_saved, out.len());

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

    fn record_rejected_batch(
        &mut self,
        actor: &str,
        msg: &str,
        conflict_path: Option<String>,
    ) -> Vec<Event> {
        self.metrics.record_rejected_edit(actor, msg.len());
        vec![
            Event::Conflict {
                actor: actor.to_string(),
                path: conflict_path.unwrap_or_default(),
                reason: msg.lines().next().unwrap_or("conflict").to_string(),
            },
            Event::StatsUpdated {
                stats: self.metrics.summary(None),
            },
        ]
    }

    fn stage_ops(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        ops: &[EditOp],
        actor: &str,
        tx_id: u64,
        expect_subs: Option<usize>,
    ) -> Result<BatchAccumulator, OpErr> {
        let mut acc = BatchAccumulator::default();
        let mut sub_total = 0usize;
        let mut sub_counts = Vec::new();
        for op in ops {
            let applied = self.apply_single_op_staged(staged, op, actor, tx_id)?;
            if let EditOp::Sub { path, .. } = op {
                sub_total += applied.substitutions;
                sub_counts.push(format!("{path} {}", applied.substitutions));
            }
            acc.added += applied.added;
            acc.removed += applied.removed;
            acc.output_bytes_saved = acc
                .output_bytes_saved
                .saturating_add(applied.output_bytes_saved);
            acc.touched_files.extend(applied.paths);
            acc.inverse_ops.extend(applied.inverses);
            acc.summary_lines.push(applied.header);
            acc.boundary_views.push(applied.boundary_view);
            acc.combined_diff.push_str(&applied.diff);
        }
        if let Some(expected) = expect_subs
            && expected != sub_total
        {
            let msg = format!(
                "MISMATCH sub expected {expected} substitutions in total, found {sub_total} ({})\n",
                sub_counts.join(", ")
            );
            return Err((2, msg, None));
        }
        Ok(acc)
    }

    fn preload_batch_paths(&mut self, ops: &[EditOp]) -> Result<BTreeSet<PathBuf>, (i32, String)> {
        let mut needed = BTreeSet::new();
        for op in ops {
            let paths: Vec<&str> = match op {
                EditOp::Replace { path, .. }
                | EditOp::Insert { path, .. }
                | EditOp::Delete { path, .. }
                | EditOp::Sub { path, .. } => vec![path.as_str()],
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
            EditOp::Sub {
                path,
                version,
                pattern,
                replacement,
                start,
                end,
                expect,
            } => {
                let spec = SubSpec {
                    path,
                    version: *version,
                    pattern,
                    replacement,
                    start: *start,
                    end: *end,
                    expect: *expect,
                };
                self.stage_sub(staged, spec, actor, tx_id)
            }
        }
    }

    fn stage_sub(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        spec: SubSpec<'_>,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let rel = self
            .store
            .resolve_rel_path(spec.path)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        let regex = compile_sub_regex(&spec)?;
        let buf = staged.get_mut(&rel).expect("preloaded");
        let (scope_start, scope_end) = sub_scope(buf, &spec)?;
        let scope = &buf.lines[scope_start - 1..scope_end];
        let (runs, substitutions) = compute_sub_runs(scope, scope_start, &regex, spec.replacement);
        check_sub_outcome(buf, &spec, &runs, substitutions)?;

        let diff = render_sub_diff(&buf.lines, &runs);
        let mut inverses = Vec::new();
        let mut changed = 0usize;
        let mut changed_bytes = 0usize;
        // Bottom-up order keeps each earlier run start valid for rebasing
        // and lets every run stay a separate history delta.
        for run in runs.iter().rev() {
            let run_len = run.new_lines.len();
            let (removed_lines, _) =
                buf.apply_splice(run.start, run_len, run.new_lines.clone(), actor, tx_id);
            changed += run_len;
            changed_bytes += lines_byte_len(&removed_lines);
            inverses.push(InverseSplice {
                path: rel.clone(),
                start: run.start,
                inserted_len: run_len,
                removed_lines,
            });
        }

        let first = runs.first().map_or(0, |run| run.start);
        let last = runs.last().map_or(0, SubRun::last_line);
        let header = format!(
            "{}@v{} sub {substitutions} matches on {changed} lines (first {first}, last {last})",
            rel.display(),
            buf.version
        );
        let labeled_diff = format!("--- a/{}\n+++ b/{}\n{diff}", rel.display(), rel.display());
        Ok(AppliedOpOutput {
            paths: vec![rel],
            added: changed,
            removed: changed,
            output_bytes_saved: changed_bytes
                .saturating_sub(spec.pattern.len() + spec.replacement.len()),
            substitutions,
            header,
            boundary_view: String::new(),
            diff: labeled_diff,
            inverses,
        })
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
        let ResolvedTarget {
            start,
            end,
            shift,
            snaps,
        } = resolve_target_range(buf, spec)?;
        let old_len = end - start + 1;
        let new_lines = replacement.map_or_else(Vec::new, split_input_text);
        let new_len = new_lines.len();
        let (removed_lines, diff) = buf.apply_splice(start, old_len, new_lines, actor, tx_id);
        let removed_bytes = lines_byte_len(&removed_lines);
        let output_bytes_saved = removed_bytes.saturating_sub(spec.anchor_bytes());
        let target = format!("{}@v{}", rel.display(), buf.version);
        let kind = if new_len == 0 { "deleted, " } else { "" };
        let header = format!(
            "{target} {} ({kind}+{new_len} -{old_len}, rebased {shift:+}){}",
            region_label(start, new_len),
            snap_suffix(&snaps)
        );
        let boundary_view = buf.boundary_view(start, new_len);
        let labeled_diff = format!("--- a/{}\n+++ b/{}\n{diff}", rel.display(), rel.display());
        Ok(AppliedOpOutput {
            paths: vec![rel.clone()],
            added: new_len,
            removed: old_len,
            output_bytes_saved,
            substitutions: 0,
            header,
            boundary_view,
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
        let mut snaps = Vec::new();
        let (insert_at, shift, anchor_indent) =
            if buf.lines.is_empty() && anchor_line == 1 && anchor_match.is_none() {
                (1usize, 0isize, None)
            } else {
                let (rebased_line, _, shift) =
                    buf.rebase_span(version, anchor_line, anchor_line)
                        .map_err(|conflict| format_conflict(&rel, conflict))?;
                let resolved_line = resolve_line_anchor(
                    buf,
                    version,
                    rebased_line,
                    anchor_match,
                    "anchor",
                    &mut snaps,
                )?;
                let indent = (!raw && !buf.lines.is_empty())
                    .then(|| leading_ws(&buf.lines[resolved_line - 1]).to_string());
                let insert_at = if is_after {
                    resolved_line + 1
                } else {
                    resolved_line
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
            "{}@v{} {} (inserted, +{new_len} -0, rebased {shift:+}){}",
            rel.display(),
            buf.version,
            region_label(insert_at, new_len),
            snap_suffix(&snaps)
        );
        let boundary_view = buf.boundary_view(insert_at, new_len);
        let labeled_diff = format!("--- a/{}\n+++ b/{}\n{diff}", rel.display(), rel.display());
        Ok(AppliedOpOutput {
            paths: vec![rel.clone()],
            added: new_len,
            removed: 0,
            output_bytes_saved: 0,
            substitutions: 0,
            header,
            boundary_view,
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

        let mut snaps;
        let (src_start, src_len, moved_lines, src_diff, src_ver) = {
            let src_buf = staged.get_mut(&src_rel).expect("preloaded");
            let ResolvedTarget {
                start,
                end,
                snaps: source_snaps,
                ..
            } = resolve_target_range(src_buf, spec)?;
            snaps = source_snaps;
            let old_len = end - start + 1;
            let (removed, diff) = src_buf.apply_splice(start, old_len, Vec::new(), actor, tx_id);
            (start, old_len, removed, diff, src_buf.version)
        };

        let (insert_at, dst_diff, dst_ver, boundary_view) = {
            let dst_buf = staged.get_mut(&dst_rel).expect("preloaded");
            let resolved_dst = resolve_move_dest(dst_buf, dest, dst_anchor, &mut snaps)?;
            let insert_at = resolved_dst + usize::from(is_after);
            let (_, diff) = dst_buf.apply_splice(insert_at, 0, moved_lines.clone(), actor, tx_id);
            let view = dst_buf.boundary_view(insert_at, src_len);
            (insert_at, diff, dst_buf.version, view)
        };

        let output_bytes_saved = move_bytes_saved(&moved_lines, spec, dest.anchor_match);
        let src_disp = src_rel.display();
        let dst_disp = dst_rel.display();
        let header = format!(
            "moved {src_len} lines {src_disp}@v{src_ver} -> {dst_disp}@v{dst_ver} {} (+{src_len} -{src_len}){}",
            region_label(insert_at, src_len),
            snap_suffix(&snaps)
        );
        let labeled_diff = format!(
            "--- a/{src_disp}\n+++ b/{src_disp}\n{src_diff}--- a/{dst_disp}\n+++ b/{dst_disp}\n{dst_diff}"
        );
        Ok(AppliedOpOutput {
            paths: vec![src_rel.clone(), dst_rel.clone()],
            added: src_len,
            removed: src_len,
            output_bytes_saved,
            substitutions: 0,
            header,
            boundary_view,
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

    fn resolve_commit_targets(&self, paths: &[String]) -> Result<Vec<PathBuf>, Response> {
        if paths.is_empty() {
            return Ok(self
                .buffers
                .iter()
                .filter(|(_, buf)| buf.is_dirty())
                .map(|(path, _)| path.clone())
                .collect());
        }
        let mut out = Vec::new();
        for path in paths {
            match self.store.resolve_rel_path(path) {
                Ok(rel) => out.push(rel),
                Err(err) => return Err(Response::err(3, format!("{err}\n"))),
            }
        }
        Ok(out)
    }

    pub fn commit(&mut self, paths: &[String], actor: &str, json: bool) -> (Response, Vec<Event>) {
        let targets = match self.resolve_commit_targets(paths) {
            Ok(targets) => targets,
            Err(resp) => return (resp, vec![]),
        };

        if targets.is_empty() {
            return (build_empty_commit_response(actor, json), vec![]);
        }

        if let Err(stale_resp) = self.check_targets_fresh(&targets) {
            return (stale_resp, vec![]);
        }

        let mut written = Vec::new();
        let mut file_stats = Vec::new();
        let mut total_added = 0u64;
        let mut total_removed = 0u64;
        for rel in targets {
            let Some(buf) = self.buffers.get_mut(&rel) else {
                continue;
            };
            if !buf.is_dirty() {
                continue;
            }
            let (added, removed) = buf.diff_line_counts();
            let bytes = buf.to_bytes();
            if let Err(err) = self.store.write_atomic(&rel, &bytes) {
                return (Response::err(3, format!("{err}\n")), vec![]);
            }
            buf.disk_hash = sha256_hex(&bytes);
            buf.base_lines = buf.lines.clone();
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

        let committed_tx_ids = self.mark_committed_transactions();
        self.metrics
            .record_commit(actor, &written, total_added, total_removed);

        let resp = build_commit_response(
            actor,
            &written,
            &file_stats,
            total_added,
            total_removed,
            &committed_tx_ids,
            json,
        );
        (
            resp,
            vec![
                Event::Committed {
                    files: written,
                    tx_ids: committed_tx_ids,
                    actor: actor.to_string(),
                },
                Event::StatsUpdated {
                    stats: self.metrics.summary(None),
                },
            ],
        )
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
            "tokens saved (est. bytes/4): {} total ({} in net, {} out)\ninput bytes: {} saved, {} spent\nops: {} peeks, {} finds, {} edits, {} rejected, {} commits\nfiles modified: {} (+{}/-{})\n",
            summary.est_total_tokens_saved,
            summary.est_input_tokens_saved,
            summary.est_output_tokens_saved,
            summary.totals.input_bytes_saved,
            summary.totals.input_bytes_spent,
            summary.totals.peeks,
            summary.totals.finds,
            summary.totals.edits,
            summary.totals.rejected_edits,
            summary.totals.commits,
            summary.totals.files_modified.len(),
            summary.totals.lines_added,
            summary.totals.lines_removed,
        );
        if by.is_none() && !summary.by_actor.is_empty() {
            for (actor, totals) in &summary.by_actor {
                let _ = writeln!(
                    out,
                    "  {actor}  tokens:{} ({} in net, {} out)  ops: {}p/{}f/{}e/{}r",
                    totals.est_total_tokens_saved(),
                    totals.est_input_tokens_saved(),
                    totals.est_output_tokens_saved(),
                    totals.peeks,
                    totals.finds,
                    totals.edits,
                    totals.rejected_edits,
                );
            }
        }
        (Response::ok_with_data(out, payload), vec![])
    }
}

#[derive(Debug, Serialize)]
struct CommittedFileStat {
    path: String,
    lines_added: u64,
    lines_removed: u64,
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
        let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
        return Response::ok_with_data(text, payload);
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
        let text = serde_json::to_string_pretty(&payload).unwrap_or_default() + "\n";
        return Response::ok_with_data(text, payload);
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

type OpErr = (i32, String, Option<String>);

#[derive(Default)]
struct BatchAccumulator {
    added: usize,
    removed: usize,
    output_bytes_saved: usize,
    touched_files: BTreeSet<PathBuf>,
    inverse_ops: Vec<InverseSplice>,
    summary_lines: Vec<String>,
    boundary_views: Vec<String>,
    combined_diff: String,
}

struct AppliedOpOutput {
    paths: Vec<PathBuf>,
    added: usize,
    removed: usize,
    output_bytes_saved: usize,
    /// Regex matches replaced by a `sub` op; zero for every other op.
    substitutions: usize,
    header: String,
    boundary_view: String,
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
            EditOp::Insert { .. } | EditOp::Sub { .. } => {
                unreachable!("Insert and Sub do not use TargetSpec")
            }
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

#[derive(Clone, Copy)]
struct SubSpec<'a> {
    path: &'a str,
    version: u64,
    pattern: &'a str,
    replacement: &'a str,
    start: Option<usize>,
    end: Option<usize>,
    expect: Option<usize>,
}

/// One maximal run of consecutive lines that a `sub` op changes.
struct SubRun {
    /// 1-based line number of the first changed line.
    start: usize,
    new_lines: Vec<String>,
}

impl SubRun {
    fn last_line(&self) -> usize {
        self.start + self.new_lines.len() - 1
    }
}

const SUB_DIFF_CONTEXT: usize = 2;

fn compile_sub_regex(spec: &SubSpec<'_>) -> Result<Regex, OpErr> {
    if spec.replacement.contains(['\n', '\r']) {
        let msg = "sub replacement must not contain a newline (sub keeps the line count)\n";
        return Err((3, msg.to_string(), None));
    }
    Regex::new(spec.pattern).map_err(|err| {
        let msg = format!("invalid regex '{}': {err}\n", spec.pattern);
        (3, msg, None)
    })
}

/// Return the 1-based inclusive scope of a `sub` op in current coordinates.
/// An empty buffer gives the empty scope `(1, 0)`.
fn sub_scope(buf: &Buffer, spec: &SubSpec<'_>) -> Result<(usize, usize), OpErr> {
    let Some(start) = spec.start else {
        if spec.end.is_some() {
            return Err((3, "sub end line needs a start line\n".to_string(), None));
        }
        return Ok((1, buf.lines.len()));
    };
    let end = spec.end.unwrap_or(start);
    let (rebased_start, rebased_end, _) = buf
        .rebase_span(spec.version, start, end)
        .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    Ok((rebased_start, rebased_end))
}

/// Substitute on each line of `scope`, whose first line has the 1-based
/// number `scope_start`. Return the changed runs and the match count.
fn compute_sub_runs(
    scope: &[String],
    scope_start: usize,
    regex: &Regex,
    replacement: &str,
) -> (Vec<SubRun>, usize) {
    let mut runs: Vec<SubRun> = Vec::new();
    let mut substitutions = 0usize;
    for (offset, line) in scope.iter().enumerate() {
        let count = regex.find_iter(line).count();
        if count == 0 {
            continue;
        }
        substitutions += count;
        let replaced = regex.replace_all(line, replacement);
        if replaced == line.as_str() {
            continue;
        }
        let line_number = scope_start + offset;
        match runs.last_mut() {
            Some(run) if run.last_line() + 1 == line_number => {
                run.new_lines.push(replaced.into_owned());
            }
            _ => runs.push(SubRun {
                start: line_number,
                new_lines: vec![replaced.into_owned()],
            }),
        }
    }
    (runs, substitutions)
}

fn check_sub_outcome(
    buf: &Buffer,
    spec: &SubSpec<'_>,
    runs: &[SubRun],
    substitutions: usize,
) -> Result<(), OpErr> {
    let target = format!("{}@v{}", buf.rel_path.display(), buf.version);
    let pattern = spec.pattern;
    let msg = if substitutions == 0 {
        format!("NO MATCH {target}: sub pattern '{pattern}' matches 0 lines\n")
    } else if let Some(expected) = spec.expect
        && expected != substitutions
    {
        format!(
            "MISMATCH {target}: sub expected {expected} substitutions of '{pattern}', found {substitutions}\n"
        )
    } else if runs.is_empty() {
        format!(
            "NO CHANGE {target}: sub found {substitutions} matches of '{pattern}' but the replacement changes 0 lines\n"
        )
    } else {
        return Ok(());
    };
    Err((2, msg, Some(buf.rel_path.display().to_string())))
}

/// Render unified hunks for same-length line replacements. Runs closer
/// than twice the context share one hunk, so hunks never overlap.
fn render_sub_diff(old_lines: &[String], runs: &[SubRun]) -> String {
    let mut out = String::new();
    let mut idx = 0;
    while idx < runs.len() {
        let mut last = idx;
        while last + 1 < runs.len()
            && runs[last + 1].start - runs[last].last_line() <= 2 * SUB_DIFF_CONTEXT + 1
        {
            last += 1;
        }
        let hunk_start = runs[idx].start.saturating_sub(SUB_DIFF_CONTEXT).max(1);
        let hunk_end = (runs[last].last_line() + SUB_DIFF_CONTEXT).min(old_lines.len());
        let hunk_len = hunk_end - hunk_start + 1;
        let _ = writeln!(
            out,
            "@@ -{hunk_start},{hunk_len} +{hunk_start},{hunk_len} @@"
        );
        let mut cursor = hunk_start;
        for run in &runs[idx..=last] {
            push_diff_lines(&mut out, ' ', &old_lines[cursor - 1..run.start - 1]);
            push_diff_lines(&mut out, '-', &old_lines[run.start - 1..run.last_line()]);
            push_diff_lines(&mut out, '+', &run.new_lines);
            cursor = run.last_line() + 1;
        }
        push_diff_lines(&mut out, ' ', &old_lines[cursor - 1..hunk_end]);
        idx = last + 1;
    }
    out
}

fn push_diff_lines(out: &mut String, sign: char, lines: &[String]) {
    for line in lines {
        out.push(sign);
        out.push_str(line);
        out.push('\n');
    }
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

const FIND_TEXT_CAP: usize = 200;
const FIND_LEAD_CONTEXT: usize = 40;
const FIND_CUT_MARK: &str = "...";

/// Append the hits of one file to `out` below a single `header` line.
/// Return `true` when a hit exists beyond the `remaining` budget.
fn scan_lines<Lines>(
    header: &str,
    lines: Lines,
    regex: &Regex,
    remaining: &mut usize,
    out: &mut String,
) -> bool
where
    Lines: IntoIterator,
    Lines::Item: AsRef<str>,
{
    let mut header_written = false;
    for (idx, line) in lines.into_iter().enumerate() {
        let line = line.as_ref();
        let Some(found) = regex.find(line) else {
            continue;
        };
        if *remaining == 0 {
            return true;
        }
        *remaining -= 1;
        if !header_written {
            let _ = writeln!(out, "{header}");
            header_written = true;
        }
        let indent = line.len() - line.trim_start().len();
        let match_start = found.start().saturating_sub(indent);
        let text = clip_hit_text(line.trim(), match_start);
        let _ = writeln!(out, "{}:{text}", idx + 1);
    }
    false
}

/// Cap `text` at `FIND_TEXT_CAP` chars and keep the byte offset
/// `match_start` inside the kept window.
fn clip_hit_text(text: &str, match_start: usize) -> String {
    if text.len() <= FIND_TEXT_CAP {
        return text.to_string();
    }
    let match_start = match_start.min(text.len());
    let match_char = text[..match_start].chars().count();
    let window_start = if match_char < FIND_TEXT_CAP {
        0
    } else {
        match_char - FIND_LEAD_CONTEXT
    };
    let mut clipped = String::new();
    if window_start > 0 {
        clipped.push_str(FIND_CUT_MARK);
    }
    let mut window = text.chars().skip(window_start);
    for _ in 0..FIND_TEXT_CAP {
        let Some(character) = window.next() else {
            return clipped;
        };
        clipped.push(character);
    }
    if window.next().is_some() {
        clipped.push_str(FIND_CUT_MARK);
    }
    clipped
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

/// A resolved 1-based inclusive target range in current coordinates.
/// `snaps` holds one note for each anchor that moved to a nearby line.
struct ResolvedTarget {
    start: usize,
    end: usize,
    shift: isize,
    snaps: Vec<String>,
}

fn resolve_target_range(buf: &Buffer, spec: TargetSpec<'_>) -> Result<ResolvedTarget, OpErr> {
    let mut snaps = Vec::new();
    if let Some(block_spec) = spec.block {
        let (kind, line) =
            BlockKind::parse_spec(block_spec).map_err(|err| (3, format!("{err}\n"), None))?;
        let (rebased_line, _, shift) = buf
            .rebase_span(spec.version, line, line)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
        let anchor_line = resolve_line_anchor(
            buf,
            spec.version,
            rebased_line,
            spec.block_match,
            "anchor",
            &mut snaps,
        )?;
        let (start, end) = select_block(&buf.lines, anchor_line, kind)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        buf.check_overlap_since(spec.version, start, end)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
        return Ok(ResolvedTarget {
            start,
            end,
            shift,
            snaps,
        });
    }

    let start = spec
        .start
        .ok_or_else(|| (3, "missing start line or --block\n".to_string(), None))?;
    let end = spec.end.unwrap_or(start);
    let (rebased_start, rebased_end, shift) = buf
        .rebase_span(spec.version, start, end)
        .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    let mut snapped_start =
        resolve_anchor(buf, rebased_start, spec.start_match, "start", &mut snaps)?;
    let mut snapped_end = resolve_anchor(buf, rebased_end, spec.end_match, "end", &mut snaps)?;
    // One anchor on a one-line span identifies the whole span, so the
    // boundary without an anchor follows the snapped boundary.
    if start == end {
        match (spec.start_match, spec.end_match) {
            (Some(_), None) => snapped_end = snapped_start,
            (None, Some(_)) => snapped_start = snapped_end,
            _ => {}
        }
    }
    if !snaps.is_empty() {
        buf.verify_snapped_span(spec.version, snapped_start, snapped_end)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    }
    Ok(ResolvedTarget {
        start: snapped_start,
        end: snapped_end,
        shift,
        snaps,
    })
}

/// Resolve an optional anchor near `line` in current coordinates. Push a
/// `{label} {line}->{resolved}` note when the anchor snaps to another line.
fn resolve_anchor(
    buf: &Buffer,
    line: usize,
    expected: Option<&str>,
    label: &str,
    snaps: &mut Vec<String>,
) -> Result<usize, OpErr> {
    let Some(expected) = expected else {
        return Ok(line);
    };
    let resolved = buf
        .resolve_anchor(line, expected)
        .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    if resolved != line {
        snaps.push(format!("{label} {line}->{resolved}"));
    }
    Ok(resolved)
}

/// Resolve a one-line anchor. The rebase validated `line` only, so a
/// snapped line must also be free of edits since `version`. Otherwise the
/// anchor can match text that the caller never read.
fn resolve_line_anchor(
    buf: &Buffer,
    version: u64,
    line: usize,
    expected: Option<&str>,
    label: &str,
    snaps: &mut Vec<String>,
) -> Result<usize, OpErr> {
    let resolved = resolve_anchor(buf, line, expected, label, snaps)?;
    if resolved != line {
        buf.verify_snapped_span(version, resolved, resolved)
            .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    }
    Ok(resolved)
}

/// Resolve the destination anchor line of a move in current coordinates.
fn resolve_move_dest(
    buf: &Buffer,
    dest: MoveDest<'_>,
    anchor_line: usize,
    snaps: &mut Vec<String>,
) -> Result<usize, OpErr> {
    let (rebased_line, _, _) = buf
        .rebase_span(dest.version, anchor_line, anchor_line)
        .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    resolve_line_anchor(
        buf,
        dest.version,
        rebased_line,
        dest.anchor_match,
        "dest",
        snaps,
    )
}

/// Format the snap notes of one op as a suffix for its `OK` header.
fn snap_suffix(snaps: &[String]) -> String {
    if snaps.is_empty() {
        String::new()
    } else {
        format!(" snapped {}", snaps.join(", "))
    }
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

fn move_bytes_saved(
    moved_lines: &[String],
    spec: TargetSpec<'_>,
    dest_anchor: Option<&str>,
) -> usize {
    let dest_anchor_bytes = dest_anchor.map_or(0, str::len);
    lines_byte_len(moved_lines)
        .saturating_mul(2)
        .saturating_sub(spec.anchor_bytes().saturating_add(dest_anchor_bytes))
}

/// Label the lines a region of `len` lines occupies from 1-based `start`.
fn region_label(start: usize, len: usize) -> String {
    if len == 0 {
        format!("at {start}")
    } else {
        format!("{start}..{}", start + len - 1)
    }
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
            let (resp, _) = ws.apply_batch(&[op], &format!("agent-{idx}"), "update", false);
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
        let (resp, _) = ws.apply_batch(&ops, "agent-1", "bad batch", false);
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
        let (resp, _) = ws.apply_batch(&[op], "agent-1", "return 2", false);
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
            ws.apply_batch(&[op_a], "agent-a", "change a", false)
                .0
                .exit_code,
            0
        );
        assert_eq!(
            ws.apply_batch(&[op_b], "agent-b", "change b", false)
                .0
                .exit_code,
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
        assert_eq!(
            ws.apply_batch(&[op_a], "agent-a", "edit a", false)
                .0
                .exit_code,
            0
        );
        assert_eq!(
            ws.apply_batch(&[op_b], "agent-b", "edit b", false)
                .0
                .exit_code,
            0
        );

        let (commit_resp, _) = ws.commit(&["a.txt".into()], "human", false);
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
        assert_eq!(
            ws.apply_batch(&ops, "agent-a", "edit both", false)
                .0
                .exit_code,
            0
        );

        disk.lock()
            .unwrap()
            .insert(PathBuf::from("b.txt"), b"external\n".to_vec());

        let (commit_resp, _) = ws.commit(&["a.txt".into(), "b.txt".into()], "human", false);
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
        assert_eq!(
            ws.apply_batch(&[op], "agent-a", "edit", false).0.exit_code,
            0
        );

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
        assert_eq!(
            ws.apply_batch(&[op], "agent-a", "edit", false).0.exit_code,
            0
        );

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
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "populate empty", false);
        assert_eq!(resp.exit_code, 0, "insert failed: {}", resp.output);
        assert_eq!(
            ws.buffers[Path::new("empty.txt")].lines,
            vec!["first line", "second line"]
        );
    }

    fn find_output(files: &[(&str, &str)], pattern: &str, max: usize) -> String {
        let (store, _) = MemFileStore::with_files(files);
        let mut ws = Workspace::new(store);
        let (resp, _) = ws.find(pattern, &[], max, "agent-a");
        assert_eq!(resp.exit_code, 0, "find failed: {}", resp.output);
        resp.output
    }

    #[test]
    fn find_groups_hits_under_one_header_per_file() {
        let out = find_output(
            &[
                ("a.py", "x = needle\ny = 2\nz = needle\n"),
                ("b.py", "nothing here\n"),
                ("c.py", "needle\n"),
            ],
            "needle",
            20,
        );
        assert_eq!(
            out,
            "a.py@v1\n1:x = needle\n3:z = needle\nc.py@v1\n1:needle\n"
        );
    }

    #[test]
    fn find_header_shows_staged_buffer_version() {
        let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "two\n")]);
        let mut ws = Workspace::new(store);
        let op = EditOp::Insert {
            path: "a.txt".into(),
            version: 1,
            pos: "before:1".into(),
            r#match: None,
            raw: false,
            text: "zero".into(),
        };
        let (edit_resp, _) = ws.apply_batch(&[op], "agent-a", "stage", false);
        assert_eq!(
            edit_resp.exit_code, 0,
            "insert failed: {}",
            edit_resp.output
        );

        let (resp, _) = ws.find("two|zero", &[], 20, "agent-a");
        assert_eq!(resp.output, "a.txt@v2\n1:zero\n3:two\nb.txt@v1\n1:two\n");
    }

    #[test]
    fn find_trims_indentation_and_trailing_whitespace() {
        let out = find_output(
            &[("a.py", "def f():\n\t    return needle  \n")],
            "needle",
            20,
        );
        assert_eq!(out, "a.py@v1\n2:return needle\n");
    }

    #[test]
    fn find_keeps_line_at_cap_whole() {
        let line = format!("needle{}", "x".repeat(FIND_TEXT_CAP - 6));
        let out = find_output(&[("a.txt", &line)], "needle", 20);
        assert_eq!(out, format!("a.txt@v1\n1:{line}\n"));
        assert!(!out.contains(FIND_CUT_MARK));
    }

    #[test]
    fn find_clips_long_line_with_early_match() {
        let line = format!("    needle{}", "x".repeat(500));
        let out = find_output(&[("a.txt", &line)], "needle", 20);
        let expected = format!("needle{}", "x".repeat(FIND_TEXT_CAP - 6));
        assert_eq!(out, format!("a.txt@v1\n1:{expected}...\n"));
    }

    #[test]
    fn find_clips_long_line_around_far_match() {
        let line = format!("{}needle{}", "a".repeat(1000), "b".repeat(1000));
        let out = find_output(&[("a.txt", &line)], "needle", 20);
        let expected = format!(
            "{}needle{}",
            "a".repeat(FIND_LEAD_CONTEXT),
            "b".repeat(FIND_TEXT_CAP - FIND_LEAD_CONTEXT - 6)
        );
        assert_eq!(out, format!("a.txt@v1\n1:...{expected}...\n"));
    }

    #[test]
    fn find_clips_far_match_near_line_end_without_trailing_mark() {
        let line = format!("{}needle tail", "a".repeat(1000));
        let out = find_output(&[("a.txt", &line)], "needle", 20);
        let expected = format!("{}needle tail", "a".repeat(FIND_LEAD_CONTEXT));
        assert_eq!(out, format!("a.txt@v1\n1:...{expected}\n"));
    }

    #[test]
    fn find_clip_never_splits_multibyte_characters() {
        let early = format!("needle{}", "é".repeat(300));
        let out_early = find_output(&[("a.txt", &early)], "needle", 20);
        let expected_early = format!("needle{}", "é".repeat(FIND_TEXT_CAP - 6));
        assert_eq!(out_early, format!("a.txt@v1\n1:{expected_early}...\n"));

        let far = format!("{}needle{}", "日".repeat(300), "本".repeat(300));
        let out_far = find_output(&[("a.txt", &far)], "needle", 20);
        let expected_far = format!(
            "{}needle{}",
            "日".repeat(FIND_LEAD_CONTEXT),
            "本".repeat(FIND_TEXT_CAP - FIND_LEAD_CONTEXT - 6)
        );
        assert_eq!(out_far, format!("a.txt@v1\n1:...{expected_far}...\n"));
    }

    #[test]
    fn find_does_not_clip_short_multibyte_line() {
        let line = "é".repeat(FIND_TEXT_CAP);
        assert!(line.len() > FIND_TEXT_CAP);
        let out = find_output(&[("a.txt", &line)], "é", 20);
        assert_eq!(out, format!("a.txt@v1\n1:{line}\n"));
    }

    #[test]
    fn find_max_truncates_and_reports() {
        let files = [("a.txt", "hit 1\nhit 2\n"), ("b.txt", "hit 3\n")];
        let out = find_output(&files, "hit", 2);
        assert_eq!(
            out,
            "a.txt@v1\n1:hit 1\n2:hit 2\n... (more matches truncated; pass --max to see more)\n"
        );

        let exact = find_output(&files, "hit", 3);
        assert_eq!(exact, "a.txt@v1\n1:hit 1\n2:hit 2\nb.txt@v1\n1:hit 3\n");
    }

    #[test]
    fn find_reports_zero_matches() {
        let out = find_output(&[("a.txt", "one\ntwo\n")], "absent", 20);
        assert_eq!(out, "0 matches\n");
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
        let (resp, events) = ws.apply_batch(&[replace_op], "agent-a", "replace", false);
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
            ws.apply_batch(&[delete_op], "agent-a", "delete", false)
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
        assert_eq!(
            ws.apply_batch(&[move_op], "agent-b", "move", false)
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
            ws.apply_batch(&[insert_op], "agent-b", "insert", false)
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
    fn rejected_batch_counts_reject_without_edit_credit() {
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
        let (resp, _) = ws.apply_batch(&ops, "agent-a", "should fail", false);
        assert_eq!(resp.exit_code, 2);
        let summary = ws.metrics.summary(None);
        assert_eq!(summary.totals.edits, 0);
        assert_eq!(summary.totals.output_bytes_saved, 0);
        assert_eq!(summary.totals.rejected_edits, 1);
        assert_eq!(summary.totals.input_bytes_spent, resp.output.len() as u64);
        assert_eq!(summary.by_actor["agent-a"].rejected_edits, 1);
    }

    fn checked_replace(version: u64, line: usize, start_match: &str, text: &str) -> EditOp {
        EditOp::Replace {
            path: "big.py".into(),
            version,
            start: Some(line),
            end: Some(line),
            start_match: Some(start_match.into()),
            end_match: None,
            block: None,
            r#match: None,
            text: text.into(),
        }
    }

    #[test]
    fn stats_nets_repeat_peeks_finds_and_edit_responses_against_first_peek() {
        let mut content = String::new();
        for idx in 1..=50 {
            let _ = writeln!(
                content,
                "line_{idx:02} = 'some payload text for line {idx:02}'"
            );
        }
        let (store, _) = MemFileStore::with_files(&[("big.py", &content)]);
        let mut ws = Workspace::new(store);

        let (first_peek, _) = ws.peek("big.py", Some(10), Some(12), None, "agent-a");
        let (second_peek, _) = ws.peek("big.py", Some(30), Some(34), None, "agent-a");
        let (find_resp, _) = ws.find("line_10", &[], 20, "agent-a");
        let edit_op = checked_replace(1, 10, "line_10", "line_10 = 'changed'");
        let (edit_resp, _) = ws.apply_batch(&[edit_op], "agent-a", "edit", false);
        assert_eq!(edit_resp.exit_code, 0, "{}", edit_resp.output);
        let stale_op = checked_replace(2, 40, "absent anchor text", "never applied");
        let (rejected, events) = ws.apply_batch(&[stale_op], "agent-a", "stale", false);
        assert_eq!(rejected.exit_code, 2, "{}", rejected.output);
        assert!(matches!(
            events.as_slice(),
            [Event::Conflict { .. }, Event::StatsUpdated { .. }]
        ));

        let summary = ws.metrics.summary(None);
        let saved = (content.len() - first_peek.output.len()) as u64;
        let spent = (second_peek.output.len()
            + find_resp.output.len()
            + edit_resp.output.len()
            + rejected.output.len()) as u64;
        assert_eq!(summary.totals.input_bytes_saved, saved);
        assert_eq!(summary.totals.input_bytes_spent, spent);
        assert_eq!(summary.totals.rejected_edits, 1);
        assert_eq!(summary.totals.edits, 1);
        assert_eq!(summary.totals.peeks, 2);
        assert_eq!(summary.est_input_tokens_saved, (saved - spent) / 4);

        let (human, _) = ws.stats(false, None, false);
        assert!(human.output.contains(" in net, "), "{}", human.output);
        assert!(
            human
                .output
                .contains(&format!("input bytes: {saved} saved, {spent} spent\n")),
            "{}",
            human.output
        );
        assert!(human.output.contains("1 edits, 1 rejected, 0 commits"));
        assert!(human.output.contains("ops: 2p/1f/1e/1r\n"));
    }

    #[test]
    fn full_diff_edit_response_bytes_count_as_spent() {
        let (store, _) = MemFileStore::with_files(&[("big.py", "alpha\nbeta\ngamma\n")]);
        let mut ws = Workspace::new(store);
        let edit_op = checked_replace(1, 2, "beta", "BETA");
        let (resp, _) = ws.apply_batch(&[edit_op], "agent-a", "edit", true);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        assert_eq!(
            ws.metrics.summary(None).totals.input_bytes_spent,
            resp.output.len() as u64
        );
    }

    #[test]
    fn exit_code_three_batch_failure_is_not_a_rejected_edit() {
        let (store, _) = MemFileStore::with_files(&[("other.py", "alpha\nbeta\n")]);
        let mut ws = Workspace::new(store);

        let (empty, _) = ws.apply_batch(&[], "agent-a", "empty", false);
        assert_eq!(empty.exit_code, 3);
        let missing_file = checked_replace(1, 1, "alpha", "ALPHA");
        let (resp, events) = ws.apply_batch(&[missing_file], "agent-a", "bad", false);
        assert_eq!(resp.exit_code, 3, "{}", resp.output);
        assert!(events.is_empty());

        let summary = ws.metrics.summary(None);
        assert_eq!(summary.totals.rejected_edits, 0);
        assert_eq!(summary.totals.input_bytes_spent, 0);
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
            ws.apply_batch(&[agent_b_op], "agent-b", "update interior", false)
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
        let (resp, _) = ws.apply_batch(&[block_replace_op], "agent-a", "replace block", false);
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
        assert_eq!(
            ws.apply_batch(&[op], "agent-a", "edit", false).0.exit_code,
            0
        );

        disk.lock().unwrap().remove(Path::new("app.txt"));

        let (commit_resp, _) = ws.commit(&["app.txt".into()], "human", false);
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
        assert_eq!(
            ws.apply_batch(&ops, "agent-a", "edit both", false)
                .0
                .exit_code,
            0
        );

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
            ws.apply_batch(&[move_op], "agent-a", "reorder", false)
                .0
                .exit_code,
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
        assert_eq!(
            ws.apply_batch(&[op_one], "agent-a", "tx1", false)
                .0
                .exit_code,
            0
        );
        assert_eq!(
            ws.apply_batch(&[op_two], "agent-b", "tx2", false)
                .0
                .exit_code,
            0
        );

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
            ws.apply_batch(&[op], "../team/bot", "fix\nheader", false)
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

    const BRACE_BLOCKS: &str = "fn a() {\n    1\n}\n\nfn b() {\n    2\n}\n";

    /// `s.txt` holds `item-001;` to `item-020;`. No line contains another.
    fn snap_workspace() -> Workspace<MemFileStore> {
        let mut content = String::new();
        for line_num in 1..=20 {
            let _ = writeln!(content, "item-{line_num:03};");
        }
        let (store, _) = MemFileStore::with_files(&[
            ("s.txt", &content),
            ("b.txt", "h1\nh2\nh3\nh4\n"),
            ("blocks.rs", BRACE_BLOCKS),
        ]);
        Workspace::new(store)
    }

    fn anchored_replace(
        span: (usize, usize),
        start_match: Option<&str>,
        end_match: Option<&str>,
    ) -> EditOp {
        EditOp::Replace {
            path: "s.txt".into(),
            version: 1,
            start: Some(span.0),
            end: Some(span.1),
            start_match: start_match.map(str::to_string),
            end_match: end_match.map(str::to_string),
            block: None,
            r#match: None,
            text: "NEW\n".into(),
        }
    }

    fn anchored_insert(pos: &str, anchor: &str) -> EditOp {
        EditOp::Insert {
            path: "s.txt".into(),
            version: 1,
            pos: pos.into(),
            r#match: Some(anchor.into()),
            raw: true,
            text: "NEW\n".into(),
        }
    }

    fn snap_lines(ws: &Workspace<MemFileStore>) -> &[String] {
        &ws.buffers[Path::new("s.txt")].lines
    }

    fn assert_snap_conflict(ws: &mut Workspace<MemFileStore>, op: EditOp, reason: &str) {
        let before = ws.buffers.get(Path::new("s.txt")).map(|buf| buf.version);
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "snap", false);
        assert_eq!(resp.exit_code, 2, "{}", resp.output);
        assert!(resp.output.starts_with("CONFLICT "), "{}", resp.output);
        assert!(resp.output.contains(reason), "{}", resp.output);
        assert!(!resp.output.contains("found"), "{}", resp.output);
        if let Some(version) = before {
            assert_eq!(ws.buffers[Path::new("s.txt")].version, version);
        }
    }

    #[test]
    fn start_anchor_snaps_one_and_two_lines_and_reports_it() {
        let cases = [
            (
                6,
                "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0) snapped start 6->5\n",
            ),
            (
                4,
                "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0) snapped start 4->5\n",
            ),
            (
                7,
                "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0) snapped start 7->5\n",
            ),
            (
                3,
                "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0) snapped start 3->5\n",
            ),
        ];
        for (aimed, header) in cases {
            let mut ws = snap_workspace();
            let op = anchored_replace((aimed, 8), Some("item-005;"), None);
            let (resp, _) = ws.apply_batch(&[op], "agent-a", "snap", false);
            assert_eq!(resp.exit_code, 0, "{}", resp.output);
            assert_eq!(
                resp.output,
                format!("{header}4|item-004;\n5|NEW\n6|item-009;\n")
            );
            assert_eq!(snap_lines(&ws).len(), 17);
        }
    }

    #[test]
    fn end_anchor_snaps_and_both_anchors_snap_independently() {
        let mut ws = snap_workspace();
        let op = anchored_replace((5, 9), None, Some("item-008;"));
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "snap", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0) snapped end 9->8\n\
             4|item-004;\n5|NEW\n6|item-009;\n"
        );

        let mut both_ws = snap_workspace();
        let op = anchored_replace((6, 7), Some("item-005;"), Some("item-008;"));
        let (resp, _) = both_ws.apply_batch(&[op], "agent-a", "snap", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0) snapped start 6->5, end 7->8\n\
             4|item-004;\n5|NEW\n6|item-009;\n"
        );
    }

    #[test]
    fn one_anchor_on_one_line_span_moves_the_whole_span() {
        let mut ws = snap_workspace();
        let op = anchored_replace((6, 6), Some("item-005;"), None);
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "snap", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 5..5 (+1 -1, rebased +0) snapped start 6->5\n\
             4|item-004;\n5|NEW\n6|item-006;\n"
        );

        let mut end_ws = snap_workspace();
        let op = anchored_replace((6, 6), None, Some("item-007;"));
        let (resp, _) = end_ws.apply_batch(&[op], "agent-a", "snap", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 7..7 (+1 -1, rebased +0) snapped end 6->7\n\
             6|item-006;\n7|NEW\n8|item-008;\n"
        );
    }

    #[test]
    fn exact_and_empty_anchors_print_no_snap_note() {
        let mut ws = snap_workspace();
        let op = anchored_replace((5, 8), Some("item-005;"), Some("item-008;"));
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "exact", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0)\n4|item-004;\n5|NEW\n6|item-009;\n"
        );

        let mut empty_ws = snap_workspace();
        let op = anchored_replace((5, 8), Some(""), Some("  "));
        let (resp, _) = empty_ws.apply_batch(&[op], "agent-a", "empty", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 5..5 (+1 -4, rebased +0)\n4|item-004;\n5|NEW\n6|item-009;\n"
        );
    }

    #[test]
    fn block_anchor_snaps_and_selects_block_from_snapped_line() {
        let mut ws = snap_workspace();
        let op = EditOp::Delete {
            path: "blocks.rs".into(),
            version: 1,
            start: None,
            end: None,
            start_match: None,
            end_match: None,
            block: Some("brace:4".into()),
            r#match: Some("fn b".into()),
        };
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "block", false);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        assert_eq!(
            resp.output,
            "OK tx#1 blocks.rs@v2 at 5 (deleted, +0 -3, rebased +0) snapped anchor 4->5\n4|\n"
        );
        assert_eq!(
            ws.buffers[Path::new("blocks.rs")].lines,
            ["fn a() {", "    1", "}", ""]
        );
    }

    #[test]
    fn insert_anchor_snaps_and_inserts_at_snapped_line() {
        let mut ws = snap_workspace();
        let op = anchored_insert("after:6", "item-005;");
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "insert", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 6..6 (inserted, +1 -0, rebased +0) snapped anchor 6->5\n\
             5|item-005;\n6|NEW\n7|item-006;\n"
        );

        let mut before_ws = snap_workspace();
        let op = anchored_insert("before:3", "item-005;");
        let (resp, _) = before_ws.apply_batch(&[op], "agent-a", "insert", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 5..5 (inserted, +1 -0, rebased +0) snapped anchor 3->5\n\
             4|item-004;\n5|NEW\n6|item-005;\n"
        );
    }

    fn anchored_move(start_match: &str, to_pos: &str, to_match: &str) -> EditOp {
        EditOp::Move {
            path: "s.txt".into(),
            version: 1,
            start: Some(3),
            end: Some(4),
            start_match: Some(start_match.into()),
            end_match: None,
            block: None,
            r#match: None,
            to_path: "b.txt".into(),
            to_version: 1,
            to_pos: to_pos.into(),
            to_match: Some(to_match.into()),
        }
    }

    #[test]
    fn move_destination_and_source_anchors_snap() {
        let mut ws = snap_workspace();
        let op = anchored_move("item-003;", "after:1", "h2");
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "move", false);
        assert_eq!(
            resp.output,
            "OK tx#1 moved 2 lines s.txt@v2 -> b.txt@v2 3..4 (+2 -2) snapped dest 1->2\n\
             2|h2\n3|item-003;\n4|item-004;\n5|h3\n"
        );

        let mut both_ws = snap_workspace();
        let op = anchored_move("item-002;", "before:4", "h3");
        let (resp, _) = both_ws.apply_batch(&[op], "agent-a", "move", false);
        assert_eq!(
            resp.output,
            "OK tx#1 moved 3 lines s.txt@v2 -> b.txt@v2 3..5 (+3 -3) \
             snapped start 3->2, dest 4->3\n\
             2|h2\n3|item-002;\n  ... (1 lines)\n5|item-004;\n6|h3\n"
        );

        let mut far_ws = snap_workspace();
        let op = anchored_move("item-003;", "after:1", "h4");
        let (resp, _) = far_ws.apply_batch(&[op], "agent-a", "move", false);
        assert_eq!(resp.exit_code, 2, "{}", resp.output);
        assert!(resp.output.contains("checksum mismatch at line 1"));
        assert_eq!(snap_lines(&far_ws).len(), 20);
    }

    #[test]
    fn snap_works_after_rebase_shift_from_other_version() {
        let mut ws = snap_workspace();
        let shift_op = EditOp::Insert {
            path: "s.txt".into(),
            version: 1,
            pos: "before:1".into(),
            r#match: None,
            raw: true,
            text: "x\ny\nz\n".into(),
        };
        let (resp, _) = ws.apply_batch(&[shift_op], "agent-b", "shift", false);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);

        let op = anchored_replace((6, 8), Some("item-005;"), None);
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "snap", false);
        assert_eq!(
            resp.output,
            "OK tx#2 s.txt@v3 8..8 (+1 -4, rebased +3) snapped start 9->8\n\
             7|item-004;\n8|NEW\n9|item-009;\n"
        );
    }

    #[test]
    fn stale_one_line_replace_snaps_for_every_line_and_offset_after_shift() {
        for line in 1..=20usize {
            for offset in -3isize..=3 {
                let Some(aimed) = line.checked_add_signed(offset) else {
                    continue;
                };
                if aimed == 0 || aimed > 20 {
                    continue;
                }
                let mut ws = snap_workspace();
                let (resp, _) = ws.apply_batch(
                    &[insert_raw("s.txt", "before:1", "x\ny\n")],
                    "agent-b",
                    "shift",
                    false,
                );
                assert_eq!(resp.exit_code, 0, "{}", resp.output);

                let anchor = format!("item-{line:03};");
                let op = anchored_replace((aimed, aimed), Some(&anchor), None);
                let (resp, _) = ws.apply_batch(&[op], "agent-a", "snap", false);
                if offset.unsigned_abs() > 2 {
                    assert_eq!(resp.exit_code, 2, "line {line} offset {offset}");
                    assert_eq!(snap_lines(&ws).len(), 22);
                    continue;
                }
                assert_eq!(resp.exit_code, 0, "line {line} offset {offset}");
                assert_eq!(snap_lines(&ws)[line + 1], "NEW");
                assert_eq!(resp.output.contains("snapped"), offset != 0);
                assert!(!snap_lines(&ws).contains(&anchor));
            }
        }
    }

    #[test]
    fn anchor_three_lines_away_and_ambiguous_anchor_conflict() {
        let mut ws = snap_workspace();
        let far = anchored_replace((8, 9), Some("item-005;"), None);
        assert_snap_conflict(
            &mut ws,
            far,
            "checksum mismatch at line 8: expected \"item-005;\"\n",
        );
        let far_end = anchored_replace((1, 5), None, Some("item-008;"));
        assert_snap_conflict(&mut ws, far_end, "checksum mismatch at line 5");
        let far_insert = anchored_insert("after:2", "item-005;");
        assert_snap_conflict(&mut ws, far_insert, "checksum mismatch at line 2");
        assert_eq!(snap_lines(&ws).len(), 20);

        let (store, _) = MemFileStore::with_files(&[("s.txt", "}\nfn a() {\n}\nfn b() {\n}\n")]);
        let mut ambiguous_ws = Workspace::new(store);
        let ambiguous = anchored_replace((4, 4), Some("}"), None);
        assert_snap_conflict(
            &mut ambiguous_ws,
            ambiguous,
            "checksum mismatch at line 4: expected \"}\"\n",
        );
        assert_eq!(snap_lines(&ambiguous_ws)[3], "fn b() {");
    }

    #[test]
    fn snap_that_inverts_the_span_conflicts() {
        let mut ws = snap_workspace();
        let op = anchored_replace((5, 6), Some("item-007;"), None);
        assert_snap_conflict(&mut ws, op, "snapped anchors give inverted range 7..6");
        let op = anchored_replace((6, 7), Some("item-007;"), Some("item-006;"));
        assert_snap_conflict(&mut ws, op, "snapped anchors give inverted range 7..6");
        assert_eq!(snap_lines(&ws).len(), 20);
    }

    #[test]
    fn snap_near_file_edges_stays_in_bounds() {
        let mut ws = snap_workspace();
        let op = anchored_replace((1, 1), Some("item-002;"), None);
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "top", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 2..2 (+1 -1, rebased +0) snapped start 1->2\n\
             1|item-001;\n2|NEW\n3|item-003;\n"
        );

        let mut last_ws = snap_workspace();
        let op = anchored_replace((19, 20), Some("item-020;"), None);
        let (resp, _) = last_ws.apply_batch(&[op], "agent-a", "bottom", false);
        assert_eq!(
            resp.output,
            "OK tx#1 s.txt@v2 20..20 (+1 -1, rebased +0) snapped start 19->20\n\
             19|item-019;\n20|NEW\n"
        );

        let mut miss_ws = snap_workspace();
        let top_miss = anchored_replace((1, 1), Some("item-004;"), None);
        assert_snap_conflict(&mut miss_ws, top_miss, "checksum mismatch at line 1");
        let bottom_miss = anchored_replace((20, 20), Some("item-017;"), None);
        assert_snap_conflict(&mut miss_ws, bottom_miss, "checksum mismatch at line 20");
    }

    /// Stage an edit by `agent-b` that rewrites line 5 and keeps its text.
    fn workspace_with_concurrent_edit_on_line_five() -> Workspace<MemFileStore> {
        let mut ws = snap_workspace();
        let mut concurrent = anchored_replace((5, 5), Some("item-005;"), None);
        if let EditOp::Replace { text, .. } = &mut concurrent {
            *text = "item-005; // changed\n".into();
        }
        let (resp, _) = ws.apply_batch(&[concurrent], "agent-b", "concurrent", false);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        ws
    }

    #[test]
    fn snap_onto_concurrently_edited_lines_conflicts() {
        let mut ws = workspace_with_concurrent_edit_on_line_five();

        let start_snap = anchored_replace((6, 8), Some("item-005;"), None);
        assert_snap_conflict(
            &mut ws,
            start_snap,
            "(tx#1 agent-b): overlapping edit at 5..5",
        );
        let end_snap = anchored_replace((2, 4), None, Some("item-005;"));
        assert_snap_conflict(
            &mut ws,
            end_snap,
            "(tx#1 agent-b): overlapping edit at 5..5",
        );
        let widened = anchored_replace((6, 8), Some("item-004;"), None);
        assert_snap_conflict(&mut ws, widened, "(tx#1 agent-b): overlapping edit at 5..5");
        let insert_snap = anchored_insert("after:6", "item-005;");
        assert_snap_conflict(
            &mut ws,
            insert_snap,
            "(tx#1 agent-b): overlapping edit at 5..5",
        );
        assert_eq!(snap_lines(&ws)[4], "item-005; // changed");

        let current = EditOp::Replace {
            path: "s.txt".into(),
            version: 2,
            start: Some(6),
            end: Some(8),
            start_match: Some("item-005;".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "NEW\n".into(),
        };
        let (resp, _) = ws.apply_batch(&[current], "agent-a", "current", false);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        assert!(
            resp.output.contains("snapped start 6->5"),
            "{}",
            resp.output
        );
    }

    #[test]
    fn snap_beside_concurrent_edit_still_applies() {
        let mut ws = workspace_with_concurrent_edit_on_line_five();
        let op = anchored_replace((8, 9), Some("item-007;"), None);
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "beside", false);
        assert_eq!(
            resp.output,
            "OK tx#2 s.txt@v3 7..7 (+1 -3, rebased +0) snapped start 8->7\n\
             6|item-006;\n7|NEW\n8|item-010;\n"
        );
    }

    #[test]
    fn large_span_conflict_prints_head_and_tail_only() {
        let mut content = String::new();
        for line_num in 1..=300 {
            let _ = writeln!(content, "row-{line_num:03};");
        }
        let (store, _) = MemFileStore::with_files(&[("s.txt", &content)]);
        let mut ws = Workspace::new(store);
        let (resp, _) = ws.apply_batch(
            &[anchored_replace((150, 150), None, None)],
            "agent-b",
            "inner",
            false,
        );
        assert_eq!(resp.exit_code, 0, "{}", resp.output);

        let (resp, events) = ws.apply_batch(
            &[anchored_replace((51, 250), None, None)],
            "agent-a",
            "big",
            false,
        );
        assert_eq!(resp.exit_code, 2);
        let mut expected = String::from(
            "CONFLICT s.txt@v2 (tx#1 agent-b): overlapping edit at 150..150 conflicts with \
             51..250\ns.txt@v2  47..254 (14/300 lines)\n",
        );
        for line_num in 47..=53 {
            let _ = writeln!(expected, "{line_num}|row-{line_num:03};");
        }
        expected.push_str("  ... (194 lines)\n");
        for line_num in 248..=254 {
            let _ = writeln!(expected, "{line_num}|row-{line_num:03};");
        }
        assert_eq!(resp.output, expected);
        assert!(matches!(
            events.as_slice(),
            [Event::Conflict { reason, .. }, Event::StatsUpdated { .. }]
                if reason.ends_with("conflicts with 51..250")
        ));
    }

    #[test]
    fn small_span_conflict_prints_full_viewport() {
        let mut ws = snap_workspace();
        let op = anchored_replace((6, 15), Some("absent"), None);
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "small", false);
        assert_eq!(resp.exit_code, 2);
        assert_eq!(
            resp.output,
            "CONFLICT s.txt@v1: checksum mismatch at line 6: expected \"absent\"\n\
             s.txt@v1  2..10 (9/20 lines)\n2|item-002;\n3|item-003;\n4|item-004;\n\
             5|item-005;\n6|item-006;\n7|item-007;\n8|item-008;\n9|item-009;\n10|item-010;\n"
        );

        let (resp, _) = ws.apply_batch(
            &[anchored_replace((6, 15), None, None)],
            "agent-b",
            "ten",
            false,
        );
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        let stale = anchored_replace((6, 15), None, None);
        let (resp, _) = ws.apply_batch(&[stale], "agent-a", "stale", false);
        assert_eq!(resp.exit_code, 2);
        assert!(!resp.output.contains("..."), "{}", resp.output);
    }

    const TEN_LINES: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";

    fn ten_line_workspace() -> Workspace<MemFileStore> {
        let (store, _) = MemFileStore::with_files(&[("a.txt", TEN_LINES), ("b.txt", "h1\nh2\n")]);
        Workspace::new(store)
    }

    fn replace_span(version: u64, start: usize, end: usize, text: &str) -> EditOp {
        EditOp::Replace {
            path: "a.txt".into(),
            version,
            start: Some(start),
            end: Some(end),
            start_match: None,
            end_match: None,
            block: None,
            r#match: None,
            text: text.into(),
        }
    }

    fn delete_span(version: u64, start: usize, end: usize) -> EditOp {
        EditOp::Delete {
            path: "a.txt".into(),
            version,
            start: Some(start),
            end: Some(end),
            start_match: None,
            end_match: None,
            block: None,
            r#match: None,
        }
    }

    fn insert_raw(path: &str, pos: &str, text: &str) -> EditOp {
        EditOp::Insert {
            path: path.into(),
            version: 1,
            pos: pos.into(),
            r#match: None,
            raw: true,
            text: text.into(),
        }
    }

    fn assert_no_diff_labels(output: &str) {
        assert!(!output.contains("--- a/"), "unexpected label: {output}");
        assert!(!output.contains("+++ b/"), "unexpected label: {output}");
        assert!(!output.contains("@@"), "unexpected hunk: {output}");
    }

    #[test]
    fn replace_prints_seam_and_elides_long_region() {
        let mut ws = ten_line_workspace();
        let op = replace_span(1, 4, 5, "A\nB\nC\nD\n");
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "replace", false);
        assert_eq!(resp.exit_code, 0);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v2 4..7 (+4 -2, rebased +0)\n3|l3\n4|A\n  ... (2 lines)\n7|D\n8|l6\n"
        );
        assert_no_diff_labels(&resp.output);
        assert!(!resp.output.contains("l4"));
        assert!(!resp.output.contains("|B"));

        let recorded = &ws.tx_log[0].diff;
        assert!(recorded.starts_with("--- a/a.txt\n+++ b/a.txt\n@@"));
        assert!(recorded.contains("-l4\n-l5\n+A\n+B\n+C\n+D\n"));
    }

    #[test]
    fn insert_prints_seam_without_diff() {
        let mut ws = ten_line_workspace();
        let op = insert_raw("a.txt", "after:2", "X\nY\n");
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "insert", false);
        assert_eq!(resp.exit_code, 0);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v2 3..4 (inserted, +2 -0, rebased +0)\n2|l2\n3|X\n4|Y\n5|l3\n"
        );
        assert_no_diff_labels(&resp.output);
        assert!(!resp.output.contains("+X"));
        assert!(ws.tx_log[0].diff.contains("+X\n+Y\n"));
    }

    #[test]
    fn delete_prints_adjacent_lines_and_no_deleted_body() {
        let mut ws = ten_line_workspace();
        let (resp, _) = ws.apply_batch(&[delete_span(1, 4, 7)], "agent-a", "delete", false);
        assert_eq!(resp.exit_code, 0);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v2 at 4 (deleted, +0 -4, rebased +0)\n3|l3\n4|l8\n"
        );
        assert_no_diff_labels(&resp.output);
        for deleted in ["l4", "l5", "l6", "l7"] {
            assert!(!resp.output.contains(deleted), "echoed {deleted}");
        }
        assert!(ws.tx_log[0].diff.contains("-l4\n-l5\n-l6\n-l7\n"));
    }

    #[test]
    fn move_prints_destination_seam_only() {
        let mut ws = ten_line_workspace();
        let op = EditOp::Move {
            path: "a.txt".into(),
            version: 1,
            start: Some(2),
            end: Some(4),
            start_match: None,
            end_match: None,
            block: None,
            r#match: None,
            to_path: "b.txt".into(),
            to_version: 1,
            to_pos: "after:1".into(),
            to_match: None,
        };
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "move", false);
        assert_eq!(resp.exit_code, 0);
        assert_eq!(
            resp.output,
            "OK tx#1 moved 3 lines a.txt@v2 -> b.txt@v2 2..4 (+3 -3)\n\
             1|h1\n2|l2\n  ... (1 lines)\n4|l4\n5|h2\n"
        );
        assert_no_diff_labels(&resp.output);
        assert!(!resp.output.contains("l3"));
        assert!(!resp.output.contains("l5"));

        let recorded = &ws.tx_log[0].diff;
        assert!(recorded.contains("--- a/a.txt\n+++ b/a.txt\n"));
        assert!(recorded.contains("--- a/b.txt\n+++ b/b.txt\n"));
        assert!(recorded.contains("-l3\n"));
        assert!(recorded.contains("+l3\n"));
    }

    #[test]
    fn edits_at_file_edges_omit_missing_context() {
        let mut ws = ten_line_workspace();
        let steps = [
            (
                replace_span(1, 1, 1, "TOP\n"),
                "OK tx#1 a.txt@v2 1..1 (+1 -1, rebased +0)\n1|TOP\n2|l2\n",
            ),
            (
                replace_span(2, 10, 10, "END\n"),
                "OK tx#2 a.txt@v3 10..10 (+1 -1, rebased +0)\n9|l9\n10|END\n",
            ),
            (
                delete_span(3, 1, 1),
                "OK tx#3 a.txt@v4 at 1 (deleted, +0 -1, rebased +0)\n1|l2\n",
            ),
            (
                delete_span(4, 9, 9),
                "OK tx#4 a.txt@v5 at 9 (deleted, +0 -1, rebased +0)\n8|l9\n",
            ),
        ];
        for (op, expected) in steps {
            let (resp, _) = ws.apply_batch(&[op], "agent-a", "edge", false);
            assert_eq!(resp.exit_code, 0, "{}", resp.output);
            assert_eq!(resp.output, expected);
        }
    }

    #[test]
    fn diff_flag_prints_full_diff_and_no_boundary_view() {
        let mut terse_ws = ten_line_workspace();
        let mut full_ws = ten_line_workspace();
        let op = replace_span(1, 4, 4, "A\n");
        let (terse, _) = terse_ws.apply_batch(std::slice::from_ref(&op), "agent-a", "one", false);
        let (full, _) = full_ws.apply_batch(&[op], "agent-a", "one", true);
        assert_eq!(full.exit_code, 0);

        let recorded = &full_ws.tx_log[0].diff;
        assert!(recorded.starts_with("--- a/a.txt\n+++ b/a.txt\n@@ -2,5 +2,5 @@\n"));
        assert!(recorded.contains("-l4\n+A\n"));
        assert_eq!(
            full.output,
            format!("OK tx#1 a.txt@v2 4..4 (+1 -1, rebased +0)\n{recorded}")
        );
        assert!(!full.output.contains("4|A"));

        assert_eq!(&terse_ws.tx_log[0].diff, recorded);
        assert!(terse.output.contains("4|A\n"));
        assert!(!terse.output.contains("-l4"));
    }

    #[test]
    fn batch_prints_one_ok_line_and_one_view_per_op() {
        let ops = [
            replace_span(1, 2, 2, "TWO\n"),
            insert_raw("b.txt", "after:1", "X\n"),
            delete_span(1, 5, 5),
        ];
        let mut ws = ten_line_workspace();
        let (resp, _) = ws.apply_batch(&ops, "agent-a", "three ops", false);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v2 2..2 (+1 -1, rebased +0)\n1|l1\n2|TWO\n3|l3\n\
             OK tx#1 b.txt@v2 2..2 (inserted, +1 -0, rebased +0)\n1|h1\n2|X\n3|h2\n\
             OK tx#1 a.txt@v3 at 5 (deleted, +0 -1, rebased +0)\n4|l4\n5|l6\n"
        );
        assert_no_diff_labels(&resp.output);

        let mut full_ws = ten_line_workspace();
        let (full, _) = full_ws.apply_batch(&ops, "agent-a", "three ops", true);
        assert!(full.output.starts_with(
            "OK tx#1 a.txt@v2 2..2 (+1 -1, rebased +0)\n\
             OK tx#1 b.txt@v2 2..2 (inserted, +1 -0, rebased +0)\n\
             OK tx#1 a.txt@v3 at 5 (deleted, +0 -1, rebased +0)\n\
             --- a/a.txt\n+++ b/a.txt\n"
        ));
        assert_eq!(full.output.matches("--- a/").count(), 3);
        assert_eq!(full_ws.tx_log[0].diff, ws.tx_log[0].diff);
    }

    fn sub_op(path: &str, pattern: &str, replacement: &str) -> EditOp {
        EditOp::Sub {
            path: path.into(),
            version: 1,
            pattern: pattern.into(),
            replacement: replacement.into(),
            start: None,
            end: None,
            expect: None,
        }
    }

    fn sub_span(version: u64, pattern: &str, start: usize, end: Option<usize>) -> EditOp {
        EditOp::Sub {
            path: "a.txt".into(),
            version,
            pattern: pattern.into(),
            replacement: "m".into(),
            start: Some(start),
            end,
            expect: None,
        }
    }

    fn buffer_text(ws: &Workspace<MemFileStore>, path: &str) -> String {
        String::from_utf8(ws.buffers[Path::new(path)].to_bytes()).unwrap()
    }

    #[test]
    fn sub_renames_across_three_files_in_one_transaction() {
        let files = [
            ("a.rs", "fn old_name() {}\nlet x = old_name();\n"),
            ("b.rs", "use a::old_name;\n"),
            ("c.rs", "// old_name old_name\nkeep\n"),
        ];
        let (store, disk) = MemFileStore::with_files(&files);
        let mut ws = Workspace::new(store);
        let ops = [
            sub_op("a.rs", "old_name", "new_name"),
            sub_op("b.rs", "old_name", "new_name"),
            sub_op("c.rs", "old_name", "new_name"),
        ];
        let (resp, _) = ws.apply_batch_expecting(&ops, "agent-a", "rename", false, Some(5));
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        assert_eq!(
            resp.output,
            "OK tx#1 a.rs@v2 sub 2 matches on 2 lines (first 1, last 2)\n\
             OK tx#1 b.rs@v2 sub 1 matches on 1 lines (first 1, last 1)\n\
             OK tx#1 c.rs@v2 sub 2 matches on 1 lines (first 1, last 1)\n"
        );
        assert_eq!(ws.tx_log.len(), 1);
        assert_eq!(ws.tx_log[0].files.len(), 3);
        assert_eq!((ws.tx_log[0].added, ws.tx_log[0].removed), (4, 4));
        assert_eq!(
            disk.lock().unwrap()[Path::new("b.rs")],
            b"use a::old_name;\n"
        );

        let (commit_resp, _) = ws.commit(&[], "human", false);
        assert_eq!(commit_resp.exit_code, 0, "{}", commit_resp.output);
        let written = disk.lock().unwrap();
        assert_eq!(
            written[Path::new("a.rs")],
            b"fn new_name() {}\nlet x = new_name();\n"
        );
        assert_eq!(written[Path::new("b.rs")], b"use a::new_name;\n");
        assert_eq!(written[Path::new("c.rs")], b"// new_name new_name\nkeep\n");
    }

    #[test]
    fn sub_expands_capture_groups_and_counts_each_match() {
        let (store, _) =
            MemFileStore::with_files(&[("a.txt", "get_user(get_id())\nplain\nkey=value\n")]);
        let mut ws = Workspace::new(store);
        let numbered = sub_op("a.txt", r"get_(\w+)", "fetch_$1");
        let (resp, _) = ws.apply_batch(&[numbered], "agent-a", "groups", false);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v2 sub 2 matches on 1 lines (first 1, last 1)\n"
        );
        let named = sub_op("a.txt", r"(?P<head>\w+)=(?P<tail>\w+)", "${tail}=${head}");
        let (named_resp, _) = ws.apply_batch(&[named], "agent-a", "named", false);
        assert_eq!(named_resp.exit_code, 0, "{}", named_resp.output);
        assert_eq!(
            buffer_text(&ws, "a.txt"),
            "fetch_user(fetch_id())\nplain\nvalue=key\n"
        );
    }

    #[test]
    fn sub_span_limits_scope_and_rebases_after_earlier_edit() {
        let mut ws = ten_line_workspace();
        let (resp, _) = ws.apply_batch(&[sub_span(1, "l", 3, Some(5))], "agent-a", "span", false);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v2 sub 3 matches on 3 lines (first 3, last 5)\n"
        );
        assert_eq!(
            buffer_text(&ws, "a.txt"),
            "l1\nl2\nm3\nm4\nm5\nl6\nl7\nl8\nl9\nl10\n"
        );

        let insert = insert_raw("a.txt", "before:1", "top1\ntop2\n");
        assert_eq!(
            ws.apply_batch(&[insert], "agent-b", "top", false)
                .0
                .exit_code,
            0
        );
        let (rebased, _) = ws.apply_batch(&[sub_span(2, "l", 7, None)], "agent-a", "line", false);
        assert_eq!(
            rebased.output,
            "OK tx#3 a.txt@v4 sub 1 matches on 1 lines (first 9, last 9)\n"
        );
        assert_eq!(
            buffer_text(&ws, "a.txt"),
            "top1\ntop2\nl1\nl2\nm3\nm4\nm5\nl6\nm7\nl8\nl9\nl10\n"
        );
    }

    #[test]
    fn sub_span_conflicts_with_overlapping_concurrent_edit() {
        let mut ws = ten_line_workspace();
        let first = replace_span(1, 4, 4, "A\n");
        assert_eq!(
            ws.apply_batch(&[first], "agent-b", "edit", false)
                .0
                .exit_code,
            0
        );
        let (resp, events) =
            ws.apply_batch(&[sub_span(1, "l", 3, Some(5))], "agent-a", "span", false);
        assert_eq!(resp.exit_code, 2);
        assert!(
            resp.output.starts_with("CONFLICT a.txt@v2"),
            "{}",
            resp.output
        );
        assert!(matches!(
            events.as_slice(),
            [Event::Conflict { .. }, Event::StatsUpdated { .. }]
        ));
        assert_eq!(ws.buffers[Path::new("a.txt")].version, 2);
        assert_eq!(ws.tx_log.len(), 1);
    }

    #[test]
    fn sub_far_apart_changes_are_separate_splices_that_rebase_cleanly() {
        let mut ws = ten_line_workspace();
        let op = sub_op("a.txt", "^l(1|10)$", "X$1");
        let (resp, _) = ws.apply_batch(&[op], "agent-a", "edges", false);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v3 sub 2 matches on 2 lines (first 1, last 10)\n"
        );
        assert_eq!(ws.tx_log[0].inverse_ops.len(), 2);

        let between = replace_span(1, 5, 5, "FIVE\nMORE\n");
        let (other, _) = ws.apply_batch(&[between], "agent-b", "between", false);
        assert_eq!(other.exit_code, 0, "{}", other.output);
        assert_eq!(
            buffer_text(&ws, "a.txt"),
            "X1\nl2\nl3\nl4\nFIVE\nMORE\nl6\nl7\nl8\nl9\nX10\n"
        );

        let on_changed_line = replace_span(1, 10, 10, "TEN\n");
        let (conflict, _) = ws.apply_batch(&[on_changed_line], "agent-b", "overlap", false);
        assert_eq!(conflict.exit_code, 2);
    }

    #[test]
    fn sub_undo_restores_crlf_and_missing_trailing_newline_exactly() {
        let files = [("crlf.txt", "a1\r\nb\r\na2\r\n"), ("bare.txt", "a1\nb\na2")];
        let (store, disk) = MemFileStore::with_files(&files);
        let mut ws = Workspace::new(store);
        let ops = [sub_op("crlf.txt", "a", "Z"), sub_op("bare.txt", "a", "Z")];

        let (resp, _) = ws.apply_batch(&ops, "agent-a", "rename", false);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        assert_eq!(buffer_text(&ws, "crlf.txt"), "Z1\r\nb\r\nZ2\r\n");
        assert_eq!(buffer_text(&ws, "bare.txt"), "Z1\nb\nZ2");

        assert_eq!(ws.undo(None, "agent-a").0.exit_code, 0);
        for (path, content) in files {
            assert_eq!(buffer_text(&ws, path), content);
            assert!(!ws.buffers[Path::new(path)].is_dirty());
        }

        assert_eq!(
            ws.apply_batch(&ops, "agent-a", "again", false).0.exit_code,
            0
        );
        assert_eq!(ws.commit(&[], "human", false).0.exit_code, 0);
        let written = disk.lock().unwrap();
        assert_eq!(written[Path::new("crlf.txt")], b"Z1\r\nb\r\nZ2\r\n");
        assert_eq!(written[Path::new("bare.txt")], b"Z1\nb\nZ2");
    }

    #[test]
    fn sub_expect_checks_per_op_and_batch_totals() {
        let with_expect = |expect: usize| EditOp::Sub {
            path: "a.txt".into(),
            version: 1,
            pattern: "l1".into(),
            replacement: "m1".into(),
            start: None,
            end: None,
            expect: Some(expect),
        };
        let mut ws = ten_line_workspace();
        let (wrong, events) = ws.apply_batch(&[with_expect(3)], "agent-a", "wrong", false);
        assert_eq!(wrong.exit_code, 2);
        assert_eq!(
            wrong.output,
            "MISMATCH a.txt@v1: sub expected 3 substitutions of 'l1', found 2\n"
        );
        assert!(matches!(
            events.as_slice(),
            [Event::Conflict { .. }, Event::StatsUpdated { .. }]
        ));
        assert!(ws.tx_log.is_empty());

        let ops = [sub_op("a.txt", "l1", "m1"), sub_op("b.txt", "h", "k")];
        let (total_wrong, _) = ws.apply_batch_expecting(&ops, "agent-a", "wrong", false, Some(5));
        assert_eq!(total_wrong.exit_code, 2);
        assert_eq!(
            total_wrong.output,
            "MISMATCH sub expected 5 substitutions in total, found 4 (a.txt 2, b.txt 2)\n"
        );
        assert_eq!(buffer_text(&ws, "a.txt"), TEN_LINES);
        assert_eq!(ws.buffers[Path::new("b.txt")].version, 1);

        let (total_right, _) = ws.apply_batch_expecting(&ops, "agent-a", "right", false, Some(4));
        assert_eq!(total_right.exit_code, 0, "{}", total_right.output);
        assert_eq!(ws.undo(None, "agent-a").0.exit_code, 0);
        let (right, _) = ws.apply_batch(&[with_expect(2)], "agent-a", "right", false);
        assert_eq!(right.exit_code, 0, "{}", right.output);
    }

    #[test]
    fn sub_prints_no_changed_lines_by_default_and_full_diff_on_request() {
        let op = sub_op("a.txt", "l(2|9)", "m$1");
        let mut terse_ws = ten_line_workspace();
        let mut full_ws = ten_line_workspace();
        let (terse, _) = terse_ws.apply_batch(std::slice::from_ref(&op), "agent-a", "sub", false);
        let (full, _) = full_ws.apply_batch(&[op], "agent-a", "sub", true);

        let header = "OK tx#1 a.txt@v3 sub 2 matches on 2 lines (first 2, last 9)\n";
        let diff = "--- a/a.txt\n+++ b/a.txt\n\
                    @@ -1,4 +1,4 @@\n l1\n-l2\n+m2\n l3\n l4\n\
                    @@ -7,4 +7,4 @@\n l7\n l8\n-l9\n+m9\n l10\n";
        assert_eq!(terse.output, header);
        assert_eq!(full.output, format!("{header}{diff}"));
        assert_eq!(terse_ws.tx_log[0].diff, diff);
        assert_eq!(full_ws.tx_log[0].diff, diff);
    }

    #[test]
    fn sub_diff_merges_close_runs_into_one_hunk() {
        let mut ws = ten_line_workspace();
        let op = sub_op("a.txt", "l(4|6)", "m$1");
        assert_eq!(
            ws.apply_batch(&[op], "agent-a", "close", false).0.exit_code,
            0
        );
        assert_eq!(ws.tx_log[0].inverse_ops.len(), 2);
        assert_eq!(
            ws.tx_log[0].diff,
            "--- a/a.txt\n+++ b/a.txt\n\
             @@ -2,7 +2,7 @@\n l2\n l3\n-l4\n+m4\n l5\n-l6\n+m6\n l7\n l8\n"
        );
    }

    #[test]
    fn sub_works_in_batch_with_replace_and_undo_restores_both() {
        let mut ws = ten_line_workspace();
        let ops = [
            replace_span(1, 2, 2, "TWO\n"),
            sub_op("a.txt", "^l3$", "three"),
        ];
        let (resp, _) = ws.apply_batch(&ops, "agent-a", "mixed", false);
        assert_eq!(
            resp.output,
            "OK tx#1 a.txt@v2 2..2 (+1 -1, rebased +0)\n1|l1\n2|TWO\n3|l3\n\
             OK tx#1 a.txt@v3 sub 1 matches on 1 lines (first 3, last 3)\n"
        );
        assert!(buffer_text(&ws, "a.txt").starts_with("l1\nTWO\nthree\nl4\n"));
        assert_eq!(ws.undo(None, "agent-a").0.exit_code, 0);
        assert_eq!(buffer_text(&ws, "a.txt"), TEN_LINES);
    }

    #[test]
    fn sub_zero_matches_rejects_whole_batch() {
        let mut ws = ten_line_workspace();
        let ops = [sub_op("a.txt", "l", "m"), sub_op("b.txt", "l", "m")];
        let (resp, events) = ws.apply_batch(&ops, "agent-a", "partial", false);
        assert_eq!(resp.exit_code, 2);
        assert_eq!(
            resp.output,
            "NO MATCH b.txt@v1: sub pattern 'l' matches 0 lines\n"
        );
        assert!(matches!(
            events.as_slice(),
            [Event::Conflict { .. }, Event::StatsUpdated { .. }]
        ));
        assert!(ws.tx_log.is_empty());
        assert_eq!(ws.buffers[Path::new("a.txt")].version, 1);
        assert_eq!(buffer_text(&ws, "a.txt"), TEN_LINES);
        let totals = ws.metrics.summary(None).totals;
        assert_eq!(totals.edits, 0);
        assert_eq!(totals.rejected_edits, 1);
        assert_eq!(totals.input_bytes_spent, resp.output.len() as u64);
    }

    #[test]
    fn sub_rejects_match_that_changes_no_line() {
        let mut ws = ten_line_workspace();
        let (resp, _) = ws.apply_batch(&[sub_op("a.txt", "l1", "l1")], "agent-a", "same", false);
        assert_eq!(resp.exit_code, 2);
        assert_eq!(
            resp.output,
            "NO CHANGE a.txt@v1: sub found 2 matches of 'l1' but the replacement changes 0 lines\n"
        );
        assert!(ws.tx_log.is_empty());
    }

    #[test]
    fn sub_rejects_bad_arguments_with_exit_3() {
        let mut ws = ten_line_workspace();
        let end_only = EditOp::Sub {
            path: "a.txt".into(),
            version: 1,
            pattern: "l".into(),
            replacement: "m".into(),
            start: None,
            end: Some(3),
            expect: None,
        };
        let cases = [
            (sub_op("a.txt", "(", "m"), "invalid regex '(':"),
            (
                sub_op("a.txt", "l", "m\nn"),
                "sub replacement must not contain a newline",
            ),
            (
                sub_op("a.txt", "l", "m\r"),
                "sub replacement must not contain a newline",
            ),
            (end_only, "sub end line needs a start line"),
        ];
        for (op, expected) in cases {
            let (resp, events) = ws.apply_batch(&[op], "agent-a", "bad", false);
            assert_eq!(resp.exit_code, 3, "{}", resp.output);
            assert!(resp.output.starts_with(expected), "{}", resp.output);
            assert!(events.is_empty());
        }
        assert!(ws.tx_log.is_empty());
        assert_eq!(buffer_text(&ws, "a.txt"), TEN_LINES);
    }

    #[test]
    fn sub_records_changed_line_bytes_minus_arguments_as_saved() {
        let (store, _) = MemFileStore::with_files(&[("a.txt", "alpha old\nbeta\ngamma old\n")]);
        let mut ws = Workspace::new(store);
        let (resp, _) = ws.apply_batch(&[sub_op("a.txt", "old", "new")], "agent-a", "sub", false);
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        // Two changed lines of 10 bytes each, minus 3 pattern and 3 replacement bytes.
        assert_eq!(ws.metrics.summary(None).totals.output_bytes_saved, 14);
    }

    /// Deterministic generator for the sub property test.
    struct CaseRng(u64);

    impl CaseRng {
        fn below(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).unwrap() % bound
        }

        fn content(&mut self) -> String {
            let mut content = String::new();
            for _ in 0..self.below(12) {
                for _ in 0..self.below(7) {
                    content.push(['a', 'a', 'b', ' ', '_'][self.below(5)]);
                }
                content.push('\n');
            }
            if self.below(2) == 0 {
                content.pop();
            }
            content
        }
    }

    fn check_sub_property_case(rng: &mut CaseRng, case: usize) {
        let content = rng.content();
        let (store, _) = MemFileStore::with_files(&[("p.txt", &content)]);
        let mut ws = Workspace::new(store);
        let rel = Path::new("p.txt");
        let original = ws.ensure_loaded(rel).unwrap().lines.clone();
        let (start, end) = if original.is_empty() || rng.below(2) == 0 {
            (None, None)
        } else {
            let start = 1 + rng.below(original.len());
            let end = start + rng.below(original.len() - start + 1);
            (Some(start), Some(end))
        };

        let regex = Regex::new("a+").unwrap();
        let replacement = ["[$0]", "b", "a"][rng.below(3)];
        let mut expected = original.clone();
        let scope = start.unwrap_or(1) - 1..end.unwrap_or(original.len());
        for line in &mut expected[scope] {
            *line = regex.replace_all(line, replacement).into_owned();
        }
        let op = EditOp::Sub {
            path: "p.txt".into(),
            version: 1,
            pattern: "a+".into(),
            replacement: replacement.into(),
            start,
            end,
            expect: None,
        };

        let (resp, _) = ws.apply_batch(&[op], "agent-a", "property", false);
        let label = format!("case {case}: {content:?} {start:?}..{end:?} {replacement}");
        if expected == original {
            assert_eq!(resp.exit_code, 2, "{label}");
            assert_eq!(ws.buffers[rel].version, 1, "{label}");
            return;
        }
        assert_eq!(resp.exit_code, 0, "{label}: {}", resp.output);
        assert_eq!(ws.buffers[rel].lines, expected, "{label}");
        let changed = original
            .iter()
            .zip(&expected)
            .filter(|(old, new)| old != new)
            .count();
        assert_eq!(
            (ws.tx_log[0].added, ws.tx_log[0].removed),
            (changed, changed)
        );

        assert_eq!(ws.undo(None, "agent-a").0.exit_code, 0, "{label}");
        assert_eq!(ws.buffers[rel].lines, original, "{label}");
        assert_eq!(buffer_text(&ws, "p.txt"), content, "{label}");
    }

    #[test]
    fn sub_then_undo_round_trips_and_matches_per_line_replace_all() {
        let mut rng = CaseRng(0x5eed);
        for case in 0..500 {
            check_sub_property_case(&mut rng, case);
        }
    }
}
