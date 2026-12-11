use crate::store::FileStore;
use crate::workspace::{TxRecord, Workspace};
use std::path::Path;

/// What a staged tx still holds that is not on disk. A file whose buffer
/// has no delta of the tx past `base_version` was committed already.
impl<S: FileStore> Workspace<S> {
    pub(crate) fn has_pending_delta(&self, tx: &TxRecord, file: &Path) -> bool {
        self.buffers.get(file).is_some_and(|buf| {
            buf.history
                .iter()
                .any(|delta| delta.tx_id == tx.id && delta.version > buf.base_version)
        })
    }

    pub(crate) fn pending_diff(&self, tx: &TxRecord) -> String {
        tx.files
            .iter()
            .filter(|file| self.has_pending_delta(tx, file))
            .map(|file| filter_diff_for_path(&tx.diff, file))
            .collect()
    }
}

pub(crate) fn filter_diff_for_path(diff: &str, rel: &Path) -> String {
    let target_header = format!("--- a/{}\n", rel.display());
    let target_plus_header = format!("+++ b/{}\n", rel.display());
    let mut out = String::new();
    let mut keep = false;
    let mut lines = diff.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("--- a/")
            && let Some(next_line) = lines.peek()
            && next_line.starts_with("+++ b/")
        {
            keep = line == target_header && *next_line == target_plus_header;
        }
        if keep {
            out.push_str(line);
        }
    }
    out
}
