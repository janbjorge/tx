use crate::store::FileStore;
use crate::workspace::{TxRecord, Workspace};
use std::path::{Path, PathBuf};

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

    pub(crate) fn pending_diff(&self, tx: &TxRecord, targets: &[PathBuf]) -> String {
        tx.files
            .iter()
            .filter(|file| selected(targets, file) && self.has_pending_delta(tx, file))
            .map(|file| filter_diff_for_path(&tx.diff, file))
            .collect()
    }
}

/// Whether `targets` name `file` or a directory above it. No targets
/// select every file.
pub(crate) fn selected(targets: &[PathBuf], file: &Path) -> bool {
    targets.is_empty() || targets.iter().any(|target| file.starts_with(target))
}

pub(crate) fn filter_diff_for_path(diff: &str, rel: &Path) -> String {
    let target_header = format!("--- a/{}\n", rel.display());
    let target_plus_header = format!("+++ b/{}\n", rel.display());
    // The header of a deleted file with no lines, which has no hunk.
    let target_git_header = format!("diff --git a/{0} b/{0}\n", rel.display());
    let mut out = String::new();
    let mut keep = false;
    let mut lines = diff.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("--- a/")
            && let Some(next_line) = lines.peek()
            && (next_line.starts_with("+++ b/") || *next_line == "+++ /dev/null\n")
        {
            keep = line == target_header
                && (*next_line == target_plus_header || *next_line == "+++ /dev/null\n");
        } else if line.starts_with("diff --git a/") {
            keep = line == target_git_header;
        }
        if keep {
            out.push_str(line);
        }
    }
    out
}
