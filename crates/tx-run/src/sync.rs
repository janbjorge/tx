//! The base resync: bring tracked files of the tree in line with the
//! repository (D2 of the plan).

use crate::safefs;
use crate::state::State;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tx_domain::view::{Manifest, is_safe_path};

/// Copy each tracked file that changed in the repository since the last
/// copy, and remove the files that the repository removed. A path in the
/// manifest is owned by `apply` and stays as it is. Returns the number of
/// files copied.
pub(crate) fn resync(
    root: &Path,
    tree: &Path,
    tracked: &BTreeSet<PathBuf>,
    manifest: &Manifest,
    state: &mut State,
) -> Result<usize, String> {
    let mut copied = 0;
    for rel in tracked {
        if !is_safe_path(rel) || manifest.files.contains_key(rel) {
            continue;
        }
        let failed = |err: io::Error| format!("cannot sync {}: {err}", rel.display());
        let source = root.join(rel);
        let meta = match fs::symlink_metadata(&source) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                safefs::remove_path(tree, rel).map_err(failed)?;
                state.repo.remove(rel);
                state.tree.remove(rel);
                continue;
            }
            Err(err) => return Err(failed(err)),
        };
        if meta.is_dir() {
            continue;
        }
        let stat = crate::state::Stat::of(&meta);
        if state.repo.get(rel) == Some(&stat) && state.tree.contains_key(rel) {
            continue;
        }
        safefs::clone_file(&source, tree, rel).map_err(failed)?;
        state.repo.insert(rel.clone(), stat);
        if let safefs::Inspect::Entry(seen) = safefs::inspect(tree, rel).map_err(failed)? {
            state.tree.insert(rel.clone(), seen);
        }
        copied += 1;
    }
    state.repo.retain(|rel, _| tracked.contains(rel));
    state
        .tree
        .retain(|rel, _| tracked.contains(rel) || manifest.files.contains_key(rel));
    Ok(copied)
}
