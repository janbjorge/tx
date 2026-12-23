use crate::store::FileStore;
use crate::workspace::{InverseSplice, TxRecord, TxStatus, Workspace};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use tx_domain::buffer::{Buffer, ConflictError, FileStyle, diff_deadline};
use tx_domain::protocol::{Event, Response, TxSummary};

pub(crate) type OpErr = (i32, String, Option<String>);

/// One line edit that `exec` planned. `rel` is the path the plan resolved
/// and loaded, so staging never resolves a name again. `version` is the
/// buffer version the plan read, so each op rebases over the earlier ops of
/// the transaction.
pub(crate) enum EditOp {
    /// Lines `start..=end` become `lines`. No lines deletes them.
    Splice {
        rel: PathBuf,
        version: u64,
        start: usize,
        end: usize,
        lines: Vec<String>,
    },
    /// `text` goes before line `anchor`, or after it with `after`.
    /// Anchor line 1 of an empty buffer is the one line that need not exist.
    Insert {
        rel: PathBuf,
        version: u64,
        anchor: usize,
        after: bool,
        text: String,
    },
    DeleteFile {
        rel: PathBuf,
    },
    /// The file of a rename arrives at its new path.
    ReceiveFile {
        rel: PathBuf,
        lines: Vec<String>,
        style: FileStyle,
    },
}

impl EditOp {
    fn rel(&self) -> &Path {
        match self {
            Self::Splice { rel, .. }
            | Self::Insert { rel, .. }
            | Self::DeleteFile { rel }
            | Self::ReceiveFile { rel, .. } => rel,
        }
    }
}

#[derive(Default)]
struct TxAccumulator {
    added: usize,
    removed: usize,
    touched_files: BTreeSet<PathBuf>,
    inverse_ops: Vec<InverseSplice>,
}

/// A transaction that is in the buffers and the log. The caller builds the
/// report text and passes it to `Workspace::finish_tx`.
pub(crate) struct StagedTx {
    pub(crate) tx_id: u64,
    pub(crate) diff: String,
    summary: TxSummary,
}

impl<S: FileStore> Workspace<S> {
    /// Stage planned ops as one transaction. `exec` loaded the files and
    /// planned against them, so staging reads no file again. It records one
    /// unified diff for each touched file, not the diff of each op.
    pub(crate) fn stage_tx(
        &mut self,
        ops: &[EditOp],
        actor: &str,
        intent: &str,
        script: &str,
    ) -> Result<StagedTx, (Response, Vec<Event>)> {
        if ops.is_empty() {
            return Err((Response::err(3, "the program stages 0 edits\n"), vec![]));
        }

        let mut staged = HashMap::new();
        for op in ops {
            let rel = op.rel();
            if staged.contains_key(rel) {
                continue;
            }
            let Some(buf) = self.buffers.get(rel) else {
                let msg = format!("{} was not loaded for this transaction\n", rel.display());
                return Err((Response::err(3, msg), vec![]));
            };
            staged.insert(rel.to_path_buf(), buf.clone());
        }

        let tx_id = self.next_tx_id;
        let acc = match Self::stage_ops(&mut staged, ops, actor, tx_id) {
            Ok(acc) => acc,
            Err((code, msg, conflict_path)) => {
                let events = if code == 4 {
                    self.record_rejected_edit(actor, &msg, conflict_path)
                } else {
                    vec![]
                };
                return Err((Response::err(code, msg), events));
            }
        };

        let diff = self.whole_file_diff(&staged, &acc.touched_files);
        for (path, buf) in staged {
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
            staged_at_ms: 0,
            done_at_ms: 0,
            diff: diff.clone(),
            inverse_ops: acc.inverse_ops,
        };
        let summary = record.summary();
        self.tx_log.push(record);
        Ok(StagedTx {
            tx_id,
            diff,
            summary,
        })
    }

    /// Log a staged transaction and reply with the report text `out`.
    pub(crate) fn finish_tx(&mut self, staged: StagedTx, out: String) -> (Response, Vec<Event>) {
        let events = vec![Event::TxApplied { tx: staged.summary }];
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
            let after = &staged[rel];
            out.push_str(&after.unified_diff_from(&self.buffers[rel].lines, deadline));
        }
        out
    }

    pub(crate) fn record_rejected_edit(
        &mut self,
        actor: &str,
        msg: &str,
        conflict_path: Option<String>,
    ) -> Vec<Event> {
        let events = vec![Event::Conflict {
            actor: actor.to_string(),
            path: conflict_path.unwrap_or_default(),
            reason: msg.trim_end().to_string(),
        }];
        self.record_events(&events);
        events
    }

    fn stage_ops(
        staged: &mut HashMap<PathBuf, Buffer>,
        ops: &[EditOp],
        actor: &str,
        tx_id: u64,
    ) -> Result<TxAccumulator, OpErr> {
        let mut acc = TxAccumulator::default();
        // For each file: the history length before the transaction, and the first
        // line that the deltas of the transaction touched.
        let mut marks: HashMap<PathBuf, (usize, usize)> = HashMap::new();
        for op in ops {
            let rel = op.rel();
            let buf = staged
                .get_mut(rel)
                .expect("stage_tx copies the buffer of every op");
            let mark = marks
                .entry(rel.to_path_buf())
                .or_insert((buf.history.len(), usize::MAX));
            let inverse = match op {
                EditOp::Splice {
                    version,
                    start,
                    end,
                    lines,
                    ..
                } => {
                    let base = (*version, *mark);
                    stage_splice(rel, buf, base, (*start, *end), lines, actor, tx_id)?
                }
                EditOp::Insert {
                    version,
                    anchor,
                    after,
                    text,
                    ..
                } => {
                    let base = (*version, *mark);
                    stage_insert(rel, buf, base, (*anchor, *after), text, actor, tx_id)?
                }
                EditOp::DeleteFile { .. } => InverseSplice {
                    path: rel.to_path_buf(),
                    start: 1,
                    inserted_len: 0,
                    style: Some(buf.style()),
                    removed_lines: buf.delete_file(actor, tx_id),
                },
                EditOp::ReceiveFile { lines, style, .. } => {
                    let before = buf.style();
                    buf.receive_file(lines.clone(), *style, actor, tx_id);
                    InverseSplice {
                        path: rel.to_path_buf(),
                        start: 1,
                        inserted_len: lines.len(),
                        removed_lines: Vec::new(),
                        style: Some(before),
                    }
                }
            };
            mark.1 = mark
                .1
                .min(buf.history.last().map_or(0, |delta| delta.start));
            acc.added += inverse.inserted_len;
            acc.removed += inverse.removed_lines.len();
            acc.touched_files.insert(rel.to_path_buf());
            acc.inverse_ops.push(inverse);
        }
        Ok(acc)
    }
}

fn stage_splice(
    rel: &Path,
    buf: &mut Buffer,
    (version, mark): (u64, (usize, usize)),
    (start, end): (usize, usize),
    lines: &[String],
    actor: &str,
    tx_id: u64,
) -> Result<InverseSplice, OpErr> {
    let (start, end, _) = buf
        .rebase_span_in_tx(version, (start, end), mark)
        .map_err(|conflict| format_conflict(rel, conflict))?;
    let inserted_len = lines.len();
    let removed_lines = buf.apply_splice(start, end - start + 1, lines.to_vec(), actor, tx_id);
    Ok(InverseSplice {
        path: rel.to_path_buf(),
        start,
        inserted_len,
        removed_lines,
        style: None,
    })
}

fn stage_insert(
    rel: &Path,
    buf: &mut Buffer,
    (version, mark): (u64, (usize, usize)),
    (anchor, after): (usize, bool),
    text: &str,
    actor: &str,
    tx_id: u64,
) -> Result<InverseSplice, OpErr> {
    let insert_at = if buf.lines.is_empty() && anchor == 1 {
        1
    } else {
        let (line, _, _) = buf
            .rebase_span_in_tx(version, (anchor, anchor), mark)
            .map_err(|conflict| format_conflict(rel, conflict))?;
        line + usize::from(after)
    };
    if buf.base_lines.is_empty() && buf.lines.is_empty() && !text.is_empty() {
        buf.trailing_newline = text.ends_with('\n');
        buf.crlf = text.contains("\r\n");
    }
    let new_lines = split_input_text(text);
    let inserted_len = new_lines.len();
    buf.apply_splice(insert_at, 0, new_lines, actor, tx_id);
    Ok(InverseSplice {
        path: rel.to_path_buf(),
        start: insert_at,
        inserted_len,
        removed_lines: Vec::new(),
        style: None,
    })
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
    (4, msg, Some(rel.display().to_string()))
}

fn split_input_text(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    trimmed.split('\n').map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::MemStore;
    use std::time::{Duration, Instant};

    /// Best of three runs that stage one change in each odd line of a file
    /// of `2 * pairs` lines, as a pattern `replace` that changes separate lines does.
    fn stage_separate_lines(pairs: usize) -> Duration {
        let text = "word\nother\n".repeat(pairs);
        let rel = PathBuf::from("big.txt");
        let mut ops = Vec::new();
        for pair in (0..pairs).rev() {
            let line = 2 * pair + 1;
            ops.push(EditOp::Splice {
                rel: rel.clone(),
                version: 1,
                start: line,
                end: line,
                lines: vec!["changed".to_string()],
            });
        }
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let buf = Buffer::from_bytes(rel.clone(), text.as_bytes()).unwrap();
            let mut staged = HashMap::from([(rel.clone(), buf)]);
            let started = Instant::now();
            let result = Workspace::<MemStore>::stage_ops(&mut staged, &ops, "agent", 1);
            best = best.min(started.elapsed());
            assert!(result.is_ok());
            let buf = &staged[&rel];
            assert_eq!(buf.version, 1 + u64::try_from(pairs).unwrap());
            assert_eq!(buf.lines[..3], ["changed", "other", "changed"]);
        }
        best
    }

    #[test]
    fn staging_separate_lines_takes_linear_time() {
        let small = stage_separate_lines(1000);
        let large = stage_separate_lines(4000);
        let ratio = large.as_secs_f64() / small.as_secs_f64();
        assert!(ratio < 8.0, "4x the ops took {ratio:.1}x the time");
    }
}
