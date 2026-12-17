//! The state file of one view: what `tx` last copied or wrote.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const KIND_MASK: u32 = 0o170_000;
const KIND_SYMLINK: u32 = 0o120_000;
const KIND_DIR: u32 = 0o040_000;

/// The part of a stat that shows a change of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    size: u64,
    seconds: i64,
    nanoseconds: i64,
    inode: u64,
    mode: u32,
}

impl Stat {
    pub(crate) fn of(meta: &Metadata) -> Self {
        Self {
            size: meta.size(),
            seconds: meta.mtime(),
            nanoseconds: meta.mtime_nsec(),
            inode: meta.ino(),
            mode: meta.mode(),
        }
    }

    pub(crate) fn is_symlink(&self) -> bool {
        self.mode & KIND_MASK == KIND_SYMLINK
    }

    pub(crate) fn is_dir(&self) -> bool {
        self.mode & KIND_MASK == KIND_DIR
    }
}

/// `repo`: the repository files that `tx` copied into the tree, as they
/// were in the repository. `tree`: each tracked file in the tree as `tx`
/// left it. A file of the tree that differs from `tree` is a change.
#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) repo: BTreeMap<PathBuf, Stat>,
    pub(crate) tree: BTreeMap<PathBuf, Stat>,
}

impl State {
    /// A missing or broken file gives an empty state. Then the next sync
    /// copies every tracked file again, which is slow but correct.
    pub(crate) fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let mut state = Self::default();
        for record in bytes.split(|byte| *byte == 0) {
            let Some((tag, rel, stat)) = parse_record(record) else {
                continue;
            };
            if tag == b'R' {
                state.repo.insert(rel, stat);
            } else if tag == b'T' {
                state.tree.insert(rel, stat);
            }
        }
        state
    }

    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        let mut bytes = Vec::new();
        for (tag, map) in [(b'R', &self.repo), (b'T', &self.tree)] {
            for (rel, stat) in map {
                let head = format!(
                    "{} {} {} {} {} {} ",
                    char::from(tag),
                    stat.size,
                    stat.seconds,
                    stat.nanoseconds,
                    stat.inode,
                    stat.mode
                );
                bytes.extend_from_slice(head.as_bytes());
                bytes.extend_from_slice(rel.as_os_str().as_bytes());
                bytes.push(0);
            }
        }
        crate::safefs::write_atomic(path, &bytes)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))
    }
}

/// Fields are separated by one space. The path is last and can hold spaces.
fn parse_record(record: &[u8]) -> Option<(u8, PathBuf, Stat)> {
    let mut parts = record.splitn(7, |byte| *byte == b' ');
    let tag = *parts.next()?.first()?;
    let size = number(parts.next()?)?;
    let seconds = number(parts.next()?)?;
    let nanoseconds = number(parts.next()?)?;
    let inode = number(parts.next()?)?;
    let mode = number(parts.next()?)?;
    let rel = PathBuf::from(OsStr::from_bytes(parts.next()?));
    let stat = Stat {
        size,
        seconds,
        nanoseconds,
        inode,
        mode,
    };
    Some((tag, rel, stat))
}

fn number<T: std::str::FromStr>(field: &[u8]) -> Option<T> {
    std::str::from_utf8(field).ok()?.parse().ok()
}
