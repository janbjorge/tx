use crate::store::FileStore;
use crate::sub::SubSpec;
use crate::workspace::{InverseSplice, TxRecord, TxStatus, Workspace};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tx_domain::block::{BlockKind, select_block};
use tx_domain::buffer::{Buffer, ConflictError, diff_deadline, unified_line_diff};
use tx_domain::protocol::{EditOp, Event, Response, TxSummary};

pub(crate) type OpErr = (i32, String, Option<String>);

/// The buffers a batch stages against, and the path each raw name resolved
/// to at preload. Staging never resolves a name again, so a symlink that
/// changes during the batch cannot move an op to another file.
pub(crate) struct StagedFiles {
    buffers: HashMap<PathBuf, Buffer>,
    resolved: HashMap<String, PathBuf>,
}

impl StagedFiles {
    pub(crate) fn file(&mut self, raw: &str) -> Result<(PathBuf, &mut Buffer), OpErr> {
        let missing = || (3, format!("{raw} was not loaded for this batch\n"), None);
        let rel = self.resolved.get(raw).ok_or_else(missing)?;
        let buf = self.buffers.get_mut(rel).ok_or_else(missing)?;
        Ok((rel.clone(), buf))
    }
}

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

pub(crate) struct AppliedOpOutput {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) output_bytes_saved: usize,
    /// Regex matches replaced by a `sub` op; zero for every other op.
    pub(crate) substitutions: usize,
    pub(crate) header: String,
    pub(crate) boundary_view: String,
    pub(crate) diff: String,
    pub(crate) inverses: Vec<InverseSplice>,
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

#[derive(Clone, Copy)]
struct MoveDest<'a> {
    path: &'a str,
    version: u64,
    pos: &'a str,
    anchor_match: Option<&'a str>,
}

/// A resolved 1-based inclusive target range in current coordinates.
/// `snaps` holds one note for each anchor that moved to a nearby line.
struct ResolvedTarget {
    start: usize,
    end: usize,
    shift: isize,
    snaps: Vec<String>,
}

/// A batch that is in the buffers and the log. The caller builds the
/// report text and passes it to `Workspace::finish_batch`.
pub(crate) struct StagedBatch {
    pub(crate) tx_id: u64,
    pub(crate) summary_lines: Vec<String>,
    pub(crate) boundary_views: Vec<String>,
    pub(crate) diff: String,
    output_bytes_saved: usize,
    summary: TxSummary,
}

impl<S: FileStore> Workspace<S> {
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
        let script = serde_json::to_string_pretty(ops).unwrap_or_default();
        let staged = match self.stage_batch(ops, actor, intent, &script, expect_subs, false) {
            Ok(staged) => staged,
            Err(failure) => return failure,
        };
        let mut out = String::new();
        for (header, view) in staged.summary_lines.iter().zip(&staged.boundary_views) {
            let _ = writeln!(out, "OK tx#{} {header}", staged.tx_id);
            if !full_diff {
                out.push_str(view);
            }
        }
        if full_diff {
            out.push_str(&staged.diff);
        }
        self.finish_batch(staged, actor, out)
    }

    /// Stage a batch as one transaction. With `planned` the ops come from
    /// `exec`, which loaded the files and planned against them. Staging
    /// then reads no file again. It records one unified diff for each
    /// touched file, not the diff of each op.
    pub(crate) fn stage_batch(
        &mut self,
        ops: &[EditOp],
        actor: &str,
        intent: &str,
        script: &str,
        expect_subs: Option<usize>,
        planned: bool,
    ) -> Result<StagedBatch, (Response, Vec<Event>)> {
        if ops.is_empty() {
            return Err((Response::err(3, "batch has 0 ops\n"), vec![]));
        }

        let resolved = match self.preload_batch_paths(ops, !planned) {
            Ok(paths) => paths,
            Err((code, msg)) => return Err((Response::err(code, msg), vec![])),
        };

        let mut buffers = HashMap::new();
        for rel in resolved.values() {
            buffers
                .entry(rel.clone())
                .or_insert_with(|| self.buffers[rel].clone());
        }
        let mut staged = StagedFiles { buffers, resolved };

        let tx_id = self.next_tx_id;
        let acc = match Self::stage_ops(&mut staged, ops, actor, tx_id, expect_subs) {
            Ok(acc) => acc,
            Err((code, msg, conflict_path)) => {
                let events = if code == 2 {
                    self.record_rejected_batch(actor, &msg, conflict_path)
                } else {
                    vec![]
                };
                return Err((Response::err(code, msg), events));
            }
        };

        let diff = if planned {
            self.whole_file_diff(&staged.buffers, &acc.touched_files)
        } else {
            acc.combined_diff
        };
        for (path, buf) in staged.buffers {
            self.buffers.insert(path, buf);
        }
        self.next_tx_id += 1;

        let record = TxRecord {
            id: tx_id,
            actor: actor.to_string(),
            intent: intent.to_string(),
            script: script.to_string(),
            status: TxStatus::Staged,
            files: acc.touched_files.into_iter().collect(),
            added: acc.added,
            removed: acc.removed,
            diff: diff.clone(),
            inverse_ops: acc.inverse_ops,
        };
        let summary = record.summary();
        self.tx_log.push(record);
        Ok(StagedBatch {
            tx_id,
            summary_lines: acc.summary_lines,
            boundary_views: acc.boundary_views,
            diff,
            output_bytes_saved: acc.output_bytes_saved,
            summary,
        })
    }

    /// Record the metrics of a staged batch for the report text `out`,
    /// so that `tx stats` counts the bytes the caller really receives.
    pub(crate) fn finish_batch(
        &mut self,
        staged: StagedBatch,
        actor: &str,
        out: String,
    ) -> (Response, Vec<Event>) {
        self.metrics
            .record_edit(actor, staged.output_bytes_saved, out.len());
        let events = vec![
            Event::TxApplied { tx: staged.summary },
            Event::StatsUpdated {
                stats: self.metrics.summary(None),
            },
        ];
        self.record_events(&events);
        (Response::ok(out), events)
    }

    fn whole_file_diff(
        &self,
        staged: &HashMap<PathBuf, Buffer>,
        touched: &BTreeSet<PathBuf>,
    ) -> String {
        let mut out = String::new();
        let deadline = diff_deadline();
        for rel in touched {
            let before = &self.buffers[rel].lines;
            let after = &staged[rel];
            out.push_str(&unified_line_diff(
                rel,
                before,
                &after.lines,
                after.trailing_newline,
                after.crlf,
                deadline,
            ));
        }
        out
    }

    pub(crate) fn record_rejected_batch(
        &mut self,
        actor: &str,
        msg: &str,
        conflict_path: Option<String>,
    ) -> Vec<Event> {
        self.metrics.record_rejected_edit(actor, msg.len());
        let events = vec![
            Event::Conflict {
                actor: actor.to_string(),
                path: conflict_path.unwrap_or_default(),
                reason: msg.lines().next().unwrap_or("conflict").to_string(),
            },
            Event::StatsUpdated {
                stats: self.metrics.summary(None),
            },
        ];
        self.record_events(&events);
        events
    }

    fn stage_ops(
        staged: &mut StagedFiles,
        ops: &[EditOp],
        actor: &str,
        tx_id: u64,
        expect_subs: Option<usize>,
    ) -> Result<BatchAccumulator, OpErr> {
        let mut acc = BatchAccumulator::default();
        let mut sub_total = 0usize;
        let mut sub_counts = Vec::new();
        for op in ops {
            let applied = Self::apply_single_op_staged(staged, op, actor, tx_id)?;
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

    fn preload_batch_paths(
        &mut self,
        ops: &[EditOp],
        reread: bool,
    ) -> Result<HashMap<String, PathBuf>, (i32, String)> {
        let mut resolved = HashMap::new();
        for op in ops {
            let paths: Vec<&str> = match op {
                EditOp::Replace { path, .. }
                | EditOp::Insert { path, .. }
                | EditOp::Delete { path, .. }
                | EditOp::Sub { path, .. } => vec![path.as_str()],
                EditOp::Move { path, to_path, .. } => vec![path.as_str(), to_path.as_str()],
            };
            for path in paths {
                if resolved.contains_key(path) {
                    continue;
                }
                let rel = self
                    .store
                    .resolve_rel_path(path)
                    .map_err(|err| (3, format!("{err}\n")))?;
                if reread {
                    self.ensure_loaded(&rel)?;
                }
                resolved.insert(path.to_string(), rel);
            }
        }
        Ok(resolved)
    }

    fn apply_single_op_staged(
        staged: &mut StagedFiles,
        op: &EditOp,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        match op {
            EditOp::Replace { path, text, .. } => Self::stage_span_splice(
                staged,
                path,
                TargetSpec::from_op(op),
                Some(text),
                actor,
                tx_id,
            ),
            EditOp::Delete { path, .. } => {
                Self::stage_span_splice(staged, path, TargetSpec::from_op(op), None, actor, tx_id)
            }
            EditOp::Insert {
                path,
                version,
                pos,
                r#match,
                raw,
                text,
            } => Self::stage_insert(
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
                Self::stage_move(staged, path, TargetSpec::from_op(op), dest, actor, tx_id)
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
                Self::stage_sub(staged, spec, actor, tx_id)
            }
        }
    }

    fn stage_span_splice(
        staged: &mut StagedFiles,
        path: &str,
        spec: TargetSpec<'_>,
        replacement: Option<&str>,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let (rel, buf) = staged.file(path)?;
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
        staged: &mut StagedFiles,
        path: &str,
        version: u64,
        pos: &str,
        anchor_match: Option<&str>,
        raw: bool,
        text: &str,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let (rel, buf) = staged.file(path)?;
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
        if buf.base_lines.is_empty() && buf.lines.is_empty() && !text.is_empty() {
            buf.trailing_newline = text.ends_with('\n');
            buf.crlf = text.contains("\r\n");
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
        staged: &mut StagedFiles,
        path: &str,
        spec: TargetSpec<'_>,
        dest: MoveDest<'_>,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let (is_after, dst_anchor) =
            parse_pos(dest.pos).map_err(|err| (3, format!("{err}\n"), None))?;

        let mut snaps;
        let (src_rel, src_start, src_len, moved_lines, src_diff, src_ver) = {
            let (src_rel, src_buf) = staged.file(path)?;
            let ResolvedTarget {
                start,
                end,
                snaps: source_snaps,
                ..
            } = resolve_target_range(src_buf, spec)?;
            snaps = source_snaps;
            let old_len = end - start + 1;
            let (removed, diff) = src_buf.apply_splice(start, old_len, Vec::new(), actor, tx_id);
            (src_rel, start, old_len, removed, diff, src_buf.version)
        };

        let (dst_rel, insert_at, dst_diff, dst_ver, boundary_view) = {
            let (dst_rel, dst_buf) = staged.file(dest.path)?;
            let resolved_dst = resolve_move_dest(dst_buf, dest, dst_anchor, &mut snaps)?;
            let insert_at = resolved_dst + usize::from(is_after);
            let (_, diff) = dst_buf.apply_splice(insert_at, 0, moved_lines.clone(), actor, tx_id);
            let view = dst_buf.boundary_view(insert_at, src_len);
            (dst_rel, insert_at, diff, dst_buf.version, view)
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
}

pub(crate) fn lines_byte_len(lines: &[String]) -> usize {
    lines.iter().map(|line| line.len() + 1).sum()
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

pub(crate) fn format_conflict(rel: &Path, conflict: ConflictError) -> OpErr {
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
