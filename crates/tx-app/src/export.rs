use crate::store::FileStore;
use crate::workspace::{TxRecord, TxStatus, Workspace};
use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Write as _;
use std::path::Path;
use tx_domain::protocol::Response;

impl<S: FileStore> Workspace<S> {
    pub fn export_tar(&self, out_path: &str, by: Option<&str>) -> Response {
        let rel = match self.store.resolve_rel_path(out_path) {
            Ok(path) => path,
            Err(err) => return Response::err(3, format!("{err}\n")),
        };
        if self.store.exists(&rel) || self.buffers.contains_key(&rel) {
            return Response::err(3, format!("{out_path} already exists\n"));
        }
        let staged: Vec<(&TxRecord, String)> = self
            .tx_log
            .iter()
            .filter(|tx| tx.status == TxStatus::Staged && by.is_none_or(|actor| tx.actor == actor))
            .map(|tx| (tx, self.pending_diff(tx)))
            .filter(|(_, diff)| !diff.is_empty())
            .collect();
        if staged.is_empty() {
            return Response::err(3, "no staged transactions to export\n");
        }
        let enc = GzEncoder::new(Vec::new(), Compression::default());
        let mut tar = tar::Builder::new(enc);

        for (idx, (tx, diff)) in staged.iter().enumerate() {
            let (name, content) = format_patch_entry(idx + 1, staged.len(), tx, diff);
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
}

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

fn format_patch_entry(num: usize, total: usize, tx: &TxRecord, diff: &str) -> (String, String) {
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
        tx.actor, diff
    );
    (name, content)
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
