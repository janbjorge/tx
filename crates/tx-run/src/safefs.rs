//! File operations in the tree that never follow a symlink.
//!
//! A command can plant a symlink at any path of the tree. Each walk checks
//! every directory above the leaf with `symlink_metadata` and refuses a
//! symlink. The leaf is replaced by rename or removed by unlink, and neither
//! follows a symlink. A read opens the leaf with `O_NOFOLLOW`.
//!
//! Race window: between the check of one directory and the use of it, a
//! process that still runs from an earlier command can swap the directory
//! for a symlink. The use case holds the lock of the view and runs no
//! command during these calls, so only a leftover background process can
//! do this (limit L2 of the plan).

use crate::state::Stat;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// The value of `O_NOFOLLOW` on macOS. `std` has no name for it.
const O_NOFOLLOW: i32 = 0x0100;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) enum Parent {
    Ready(PathBuf),
    Missing,
    Symlink,
}

/// What a path of the tree holds, with the walk above it checked.
pub(crate) enum Inspect {
    Missing,
    ThroughSymlink,
    Entry(Stat),
}

fn temp_name(dir: &Path) -> PathBuf {
    let count = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tx-tmp-{}-{count}", std::process::id()))
}

fn symlink_error(rel: &Path) -> io::Error {
    io::Error::other(format!(
        "refused: a symlink is in the view path {}",
        rel.display()
    ))
}

/// Walk the directories above `rel`. With `create`, make the missing ones.
pub(crate) fn parent_of(tree: &Path, rel: &Path, create: bool) -> io::Result<Parent> {
    let mut current = tree.to_path_buf();
    let Some(dirs) = rel.parent() else {
        return Ok(Parent::Ready(current));
    };
    for component in dirs.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.is_dir() => {}
            Ok(meta) if meta.file_type().is_symlink() => return Ok(Parent::Symlink),
            Ok(_) if create => {
                fs::remove_file(&current)?;
                fs::create_dir(&current)?;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound && create => {
                fs::create_dir(&current)?;
            }
            Ok(_) => return Ok(Parent::Missing),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Parent::Missing),
            Err(err) => return Err(err),
        }
    }
    Ok(Parent::Ready(current))
}

fn leaf_of(rel: &Path) -> io::Result<&std::ffi::OsStr> {
    rel.file_name()
        .ok_or_else(|| io::Error::other("a view path has no file name"))
}

/// Replace a directory at `target`, because a rename cannot do it.
fn clear_directory(target: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(target)
        && meta.is_dir()
    {
        fs::remove_dir_all(target)?;
    }
    Ok(())
}

pub(crate) fn write_file(tree: &Path, rel: &Path, content: &[u8]) -> io::Result<()> {
    let Parent::Ready(dir) = parent_of(tree, rel, true)? else {
        return Err(symlink_error(rel));
    };
    let target = dir.join(leaf_of(rel)?);
    let temp = temp_name(&dir);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    file.write_all(content)?;
    drop(file);
    if let Ok(meta) = fs::symlink_metadata(&target)
        && meta.is_file()
    {
        fs::set_permissions(&temp, meta.permissions())?;
    }
    clear_directory(&target)?;
    fs::rename(&temp, &target)
}

/// Write a file by temporary file and rename in the same directory.
pub(crate) fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("a path has no parent"))?;
    let temp = temp_name(dir);
    fs::write(&temp, content)?;
    fs::rename(&temp, path)
}

pub(crate) fn remove_path(tree: &Path, rel: &Path) -> io::Result<()> {
    let dir = match parent_of(tree, rel, false)? {
        Parent::Ready(dir) => dir,
        Parent::Missing => return Ok(()),
        Parent::Symlink => return Err(symlink_error(rel)),
    };
    let target = dir.join(leaf_of(rel)?);
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(&target),
        Ok(_) => fs::remove_file(&target),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Copy `source` into the tree as an APFS clone. A symlink is copied as a
/// symlink.
pub(crate) fn clone_file(source: &Path, tree: &Path, rel: &Path) -> io::Result<()> {
    let Parent::Ready(dir) = parent_of(tree, rel, true)? else {
        return Err(symlink_error(rel));
    };
    let target = dir.join(leaf_of(rel)?);
    let temp = temp_name(&dir);
    let status = Command::new("cp")
        .args(["-c", "-P"])
        .arg(source)
        .arg(&temp)
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!("cp failed for {}", rel.display())));
    }
    clear_directory(&target)?;
    fs::rename(&temp, &target)
}

pub(crate) fn inspect(tree: &Path, rel: &Path) -> io::Result<Inspect> {
    let dir = match parent_of(tree, rel, false)? {
        Parent::Ready(dir) => dir,
        Parent::Missing => return Ok(Inspect::Missing),
        Parent::Symlink => return Ok(Inspect::ThroughSymlink),
    };
    match fs::symlink_metadata(dir.join(leaf_of(rel)?)) {
        Ok(meta) => Ok(Inspect::Entry(Stat::of(&meta))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Inspect::Missing),
        Err(err) => Err(err),
    }
}

/// Read a file of the tree. A symlink at the leaf is an error.
pub(crate) fn read_file(tree: &Path, rel: &Path) -> io::Result<Vec<u8>> {
    let Parent::Ready(dir) = parent_of(tree, rel, false)? else {
        return Err(symlink_error(rel));
    };
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(dir.join(leaf_of(rel)?))?;
    let mut content = Vec::new();
    file.read_to_end(&mut content)?;
    Ok(content)
}
