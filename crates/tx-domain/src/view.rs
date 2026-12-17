//! Pure plans for the views of `tx run` (ADR-0013).
//!
//! A view shows the repository plus the staged files of one agent. The
//! staged layer of the view holds those staged files. `plan_layer` says
//! how to bring that layer from its last manifest to the wanted files.
//! `write_back` says which files that a command changed become staged.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::buffer::sha256_hex;

/// File contents keyed by their path relative to the repository root.
pub type Files = BTreeMap<PathBuf, Vec<u8>>;

/// The SHA-256 of each file in a staged layer after the last plan ran.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub files: BTreeMap<PathBuf, String>,
}

impl Manifest {
    /// The manifest of a layer that holds exactly `files`.
    pub fn of(files: &Files) -> Self {
        let mut hashes = BTreeMap::new();
        for (path, content) in files {
            hashes.insert(path.clone(), sha256_hex(content));
        }
        Self { files: hashes }
    }
}

/// One change to a staged layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerOp {
    Write { path: PathBuf, content: Vec<u8> },
    Remove { path: PathBuf },
}

/// The changes that bring a layer to the wanted files, and the manifest
/// to save after all of them are done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerPlan {
    pub ops: Vec<LayerOp>,
    pub manifest: Manifest,
}

/// A path that could reach outside the layer: absolute, empty, or with
/// `.` or `..` in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsafePath(pub PathBuf);

impl fmt::Display for UnsafePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unsafe path in a view: {}", self.0.display())
    }
}

impl std::error::Error for UnsafePath {}

/// True when `path` is relative and has only normal components.
pub fn is_safe_path(path: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    for component in path.components() {
        if !matches!(component, Component::Normal(_)) {
            return false;
        }
    }
    true
}

/// The changes that turn a layer described by `last` into `wanted`.
///
/// The manifest file is on disk and a command can change it, so its paths
/// get the same check as the wanted paths.
pub fn plan_layer(wanted: &Files, last: &Manifest) -> Result<LayerPlan, UnsafePath> {
    let mut ops = Vec::new();
    for path in last.files.keys() {
        if !is_safe_path(path) {
            return Err(UnsafePath(path.clone()));
        }
        if !wanted.contains_key(path) {
            ops.push(LayerOp::Remove { path: path.clone() });
        }
    }
    let manifest = Manifest::of(wanted);
    for (path, content) in wanted {
        if !is_safe_path(path) {
            return Err(UnsafePath(path.clone()));
        }
        if last.files.get(path) != manifest.files.get(path) {
            ops.push(LayerOp::Write {
                path: path.clone(),
                content: content.clone(),
            });
        }
    }
    Ok(LayerPlan { ops, manifest })
}

/// What a command left at one path of its private write layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Written(Vec<u8>),
    Removed,
    Symlink,
}

/// Why write-back did not stage a changed tracked file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// `tx` cannot load the content as a buffer, for example a binary file.
    NotText,
    /// The command removed the file. Staged edits cannot remove a file.
    Removed,
    /// The command put a symlink at the path. `tx` never follows it.
    Symlink,
}

/// The result of write-back for one run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteBack {
    /// New staged content for each path, as an edit by the agent.
    pub stage: BTreeMap<PathBuf, String>,
    /// Changed tracked paths that stay only in the write layer.
    pub skipped: BTreeMap<PathBuf, SkipReason>,
    /// Paths to delete from the write layer, because the staged layer now
    /// holds their content or the content did not change.
    pub clear: BTreeSet<PathBuf>,
}

/// Decides which changes of a command become staged edits.
///
/// `shown` holds the content that the view showed for each tracked path
/// that the command changed. Untracked paths are build output: they stay
/// in the write layer and are never staged. `loadable` is the check that
/// `tx` uses to load a file as a buffer.
pub fn write_back(
    changes: &BTreeMap<PathBuf, Change>,
    tracked: &BTreeSet<PathBuf>,
    shown: &Files,
    loadable: impl Fn(&[u8]) -> bool,
) -> Result<WriteBack, UnsafePath> {
    let mut result = WriteBack::default();
    for (path, change) in changes {
        if !is_safe_path(path) {
            return Err(UnsafePath(path.clone()));
        }
        if !tracked.contains(path) {
            continue;
        }
        let content = match change {
            Change::Written(content) => content,
            Change::Removed => {
                result.skipped.insert(path.clone(), SkipReason::Removed);
                continue;
            }
            Change::Symlink => {
                result.skipped.insert(path.clone(), SkipReason::Symlink);
                continue;
            }
        };
        if shown.get(path) == Some(content) {
            result.clear.insert(path.clone());
            continue;
        }
        let text = match std::str::from_utf8(content) {
            Ok(text) if loadable(content) => text,
            _ => {
                result.skipped.insert(path.clone(), SkipReason::NotText);
                continue;
            }
        };
        result.stage.insert(path.clone(), text.to_string());
        result.clear.insert(path.clone());
    }
    Ok(result)
}

/// A run of old lines that the new text replaces. `old_len` 0 is a pure
/// insert before the old line `old_start`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// Index of the first replaced old line, from 0.
    pub old_start: usize,
    pub old_len: usize,
    pub new_lines: Vec<String>,
}

/// The smallest line hunks that turn `old` into `new`, in file order.
pub fn line_hunks(old: &[String], new: &[String]) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    // The old index of an op is not reliable after an insert, so count it.
    let mut old_pos = 0;
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, old, new) {
        let (tag, old_range, new_range) = op.as_tag_tuple();
        if tag != similar::DiffTag::Equal {
            hunks.push(Hunk {
                old_start: old_pos,
                old_len: old_range.len(),
                new_lines: new[new_range].to_vec(),
            });
        }
        old_pos += old_range.len();
    }
    hunks
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
