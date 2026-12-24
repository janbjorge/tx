use crate::store::FileStore;
use crate::workspace::{InverseSplice, TxRecord, TxStatus, Workspace};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use tx_domain::buffer::{Buffer, ConflictError, FileStyle, diff_deadline};
use tx_domain::protocol::{Event, Response, TxSummary};

pub(crate) type OpErr = (i32, String, Option<String>);

/// One edit that `exec` planned. `rel` is the path the plan resolved and
/// loaded, so staging never resolves a name again. The splices of a file run
/// from its bottom to its top, so none moves the lines of a later one.
pub(crate) enum EditOp {
    /// `lines` take the place of the `old_len` lines from line `start`.
    Splice {
        rel: PathBuf,
        start: usize,
        old_len: usize,
        lines: Vec<String>,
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
            Self::Splice { rel, .. } | Self::DeleteFile { rel } | Self::ReceiveFile { rel, .. } => {
                rel
            }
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
    ) -> StagedTx {
        let mut staged = HashMap::new();
        for op in ops {
            let rel = op.rel();
            if !staged.contains_key(rel) {
                staged.insert(rel.to_path_buf(), self.buffers[rel].clone());
            }
        }

        let tx_id = self.next_tx_id;
        let acc = stage_ops(&mut staged, ops, actor, tx_id);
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
        StagedTx {
            tx_id,
            diff,
            summary,
        }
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
}

fn stage_ops(
    staged: &mut HashMap<PathBuf, Buffer>,
    ops: &[EditOp],
    actor: &str,
    tx_id: u64,
) -> TxAccumulator {
    let mut acc = TxAccumulator::default();
    for op in ops {
        let rel = op.rel();
        let buf = staged
            .get_mut(rel)
            .expect("stage_tx copies the buffer of every op");
        let before = buf.style();
        let (start, inserted_len, removed_lines, style) = match op {
            EditOp::Splice {
                start,
                old_len,
                lines,
                ..
            } => {
                // An empty file has no line ends of its own to keep.
                if buf.base_lines.is_empty() && buf.lines.is_empty() {
                    buf.trailing_newline = true;
                    buf.crlf = false;
                }
                let removed = buf.apply_splice(*start, *old_len, lines.clone(), actor, tx_id);
                (*start, lines.len(), removed, None)
            }
            EditOp::DeleteFile { .. } => (1, 0, buf.delete_file(actor, tx_id), Some(before)),
            EditOp::ReceiveFile { lines, style, .. } => {
                buf.receive_file(lines.clone(), *style, actor, tx_id);
                (1, lines.len(), Vec::new(), Some(before))
            }
        };
        acc.added += inserted_len;
        acc.removed += removed_lines.len();
        acc.touched_files.insert(rel.to_path_buf());
        acc.inverse_ops.push(InverseSplice {
            path: rel.to_path_buf(),
            start,
            inserted_len,
            removed_lines,
            style,
        });
    }
    acc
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
