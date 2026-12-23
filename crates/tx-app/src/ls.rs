use crate::store::{FileStore, resolve_user_path};
use crate::workspace::Workspace;
use regex::Regex;
use std::fmt::Write as _;
use std::path::Path;
use tx_domain::buffer::Buffer;
use tx_domain::protocol::Response;

impl<S: FileStore> Workspace<S> {
    /// List the files under `paths` (the whole workspace when empty) as one
    /// `path@vN` line each, in the order of `find`. A file with staged edits
    /// has the suffix `dirty`, and a staged new file has `new`. It reads no
    /// file content and records nothing, so a large tree lists fast.
    pub(crate) fn ls(&self, paths: &[String], pattern: Option<&str>, max: usize) -> Response {
        let re = match pattern.map(Regex::new).transpose() {
            Ok(compiled) => compiled,
            Err(err) => {
                let raw = pattern.unwrap_or_default();
                return Response::err(2, format!("invalid regex '{raw}': {err}\n"));
            }
        };
        let mut roots = Vec::new();
        for path in paths {
            match resolve_user_path(&self.store, path) {
                Ok(rel) => roots.push(rel),
                Err(resp) => return resp,
            }
        }

        let mut files = self.store.list_files(&roots);
        files.retain(|rel| !self.buffers.get(rel).is_some_and(|buf| buf.deleted));
        let listed = files.len();
        for (rel, buf) in &self.buffers {
            let wanted = roots.is_empty() || roots.iter().any(|root| rel.starts_with(root));
            if buf.is_new() && buf.is_dirty() && wanted {
                files.push(rel.clone());
            }
        }
        // The disk walk is sorted already, so sort only to place staged files.
        if files.len() > listed {
            files.sort_unstable();
            files.dedup();
        }

        let mut out = String::new();
        let mut total = 0_usize;
        for rel in &files {
            if let Some(keep) = &re
                && !keep.is_match(&rel.to_string_lossy())
            {
                continue;
            }
            total += 1;
            if total <= max {
                push_entry(&mut out, rel, self.buffers.get(rel));
            }
        }

        if total == 0 {
            let mut none = Response::ok("0 files\n");
            none.exit_code = 1;
            return none;
        }
        if total > max {
            let _ = writeln!(
                out,
                "... {} more files (pass --max or narrow the path)",
                total - max
            );
        }
        Response::ok(out)
    }
}

/// A file that is not loaded reads as version 1, as in `find`.
fn push_entry(out: &mut String, rel: &Path, buf: Option<&Buffer>) {
    let version = buf.map_or(1, |loaded| loaded.version);
    let _ = write!(out, "{}@v{version}", rel.display());
    if let Some(loaded) = buf {
        if loaded.is_new() && loaded.is_dirty() {
            out.push_str(" new");
        } else if loaded.is_dirty() {
            out.push_str(" dirty");
        }
    }
    out.push('\n');
}
