//! `tx gc`: remove the views of `tx run` (ADR-0013).
//!
//! A view is safe to remove, because the next `tx run` builds it again.
//! Removal is crash-only (D3 of the plan): rename the view to a
//! `.tx-tmp-gc-*` name, then delete it. A crash between the two steps
//! leaves a name that the next gc deletes. A symlink is unlinked and never
//! followed, so a target outside the views stays as it is.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const TEMP_PREFIX: &str = ".tx-tmp-";
const LOCK: &str = "lock";

static GC_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What one gc run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GcReport {
    /// Views that gc removed, including a symlink in place of a view.
    pub removed: usize,
    /// Temporary entries from a crash that gc removed.
    pub leftovers: usize,
    /// The agents whose views are locked, so gc kept them.
    pub skipped: Vec<String>,
}

fn failed(what: &str, path: &Path, err: &io::Error) -> String {
    format!("cannot {what} {}: {err}", path.display())
}

/// Remove a path. A symlink is unlinked, and its target stays.
fn remove_entry(path: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(failed("read", path, &err)),
    };
    let result = if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    result.map_err(|err| failed("remove", path, &err))
}

/// Open the lock file of a view. A symlink at the lock path is replaced,
/// so that gc never locks a file outside the view.
fn open_lock(view: &Path) -> Result<File, String> {
    let path = view.join(LOCK);
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        remove_entry(&path)?;
    }
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|err| failed("open", &path, &err))
}

enum Outcome {
    Removed,
    InUse,
}

/// Remove one view when its lock is free. The lock stays held until the
/// view is gone.
fn remove_view(views: &Path, name: &OsString) -> Result<Outcome, String> {
    let path = views.join(name);
    let is_real_dir = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
    if !is_real_dir {
        remove_entry(&path)?;
        return Ok(Outcome::Removed);
    }
    let lock = open_lock(&path)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Outcome::InUse),
        Err(TryLockError::Error(err)) => return Err(failed("lock", &path, &err)),
    }
    let count = GC_COUNTER.fetch_add(1, Ordering::Relaxed);
    let doomed = views.join(format!("{TEMP_PREFIX}gc-{}-{count}", std::process::id()));
    fs::rename(&path, &doomed).map_err(|err| failed("rename", &path, &err))?;
    remove_entry(&doomed)?;
    Ok(Outcome::Removed)
}

fn valid_agent(agent: &str) -> Result<(), String> {
    let bad = agent.is_empty() || agent == "." || agent == ".." || agent.contains(['/', '\0']);
    if bad {
        return Err(format!("the agent name {agent:?} is not valid"));
    }
    Ok(())
}

fn view_names(views: &Path) -> Result<Vec<OsString>, String> {
    let entries = match fs::read_dir(views) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(failed("read", views, &err)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| failed("read", views, &err))?;
        names.push(entry.file_name());
    }
    names.sort();
    Ok(names)
}

/// Remove the views under `<root>/.tx/views`, or only the view of `agent`.
/// A view with a held lock stays, and the report names it.
pub fn collect(root: &Path, agent: Option<&str>) -> Result<GcReport, String> {
    let views: PathBuf = root.join(".tx").join("views");
    let names = match agent {
        Some(name) => {
            valid_agent(name)?;
            vec![OsString::from(name)]
        }
        None => view_names(&views)?,
    };
    let mut report = GcReport::default();
    for name in names {
        let text = name.to_string_lossy().into_owned();
        if agent.is_none() && text.starts_with(TEMP_PREFIX) {
            remove_entry(&views.join(&name))?;
            report.leftovers += 1;
        } else if fs::symlink_metadata(views.join(&name)).is_ok() {
            match remove_view(&views, &name)? {
                Outcome::Removed => report.removed += 1,
                Outcome::InUse => report.skipped.push(text),
            }
        }
    }
    Ok(report)
}

/// The one line for stderr, as in `tx gc: removed 2 views; skipped 1 in use (B)`.
#[must_use]
pub fn summary(report: &GcReport) -> String {
    let plural = |count: usize, word: &str| {
        if count == 1 {
            format!("{count} {word}")
        } else {
            format!("{count} {word}s")
        }
    };
    let mut parts = vec![format!("removed {}", plural(report.removed, "view"))];
    if report.leftovers > 0 {
        parts.push(format!("cleaned {}", plural(report.leftovers, "leftover")));
    }
    if !report.skipped.is_empty() {
        let names = report.skipped.join(", ");
        parts.push(format!("skipped {} in use ({names})", report.skipped.len()));
    }
    format!("tx gc: {}", parts.join("; "))
}
