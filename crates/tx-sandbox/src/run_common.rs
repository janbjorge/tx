//! Setup that both backends share: the agent name, the lock of one run per
//! agent, and the build cache.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tx_domain::view::ViewSpec;

/// The agent name becomes a path part, so it must stay one.
pub(crate) fn check_agent(agent: &str) -> Result<(), String> {
    let plain =
        !agent.is_empty() && agent != "." && agent != ".." && !agent.contains(['/', '\\', '\0']);
    if plain {
        Ok(())
    } else {
        Err(format!("agent name {agent:?} is not usable in a path"))
    }
}

/// A clone or a pull can put a symlink under `.tx/`, and the run would write
/// through it to a place outside the repository.
pub(crate) fn refuse_symlinks(root: &Path, agent: &str) -> Result<(), String> {
    let run = Path::new(".tx/run");
    let cache = Path::new(".tx/cache").join(agent);
    let paths = [
        run.join(agent).join("view"),
        run.join(format!("{agent}.lock")),
        cache.join("target"),
        cache.join("view-mtimes"),
        cache.join("view-mtimes.next"),
    ];
    for path in paths {
        let mut seen = root.to_path_buf();
        for part in path.components() {
            seen.push(part);
            // Not the metadata: the dead mount of a killed run answers after 8 s.
            if fs::read_link(&seen).is_ok() {
                return Err(format!("{} is a symlink: delete it", seen.display()));
            }
        }
    }
    Ok(())
}

/// ADR-0014 D5: one run for each agent. The OS drops the lock when the
/// process dies, so a crash cannot leave a stuck lock.
pub(crate) fn acquire_lock(path: &Path, agent: &str) -> Result<File, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(format!(
            "agent {agent} already has a run in progress ({})",
            path.display()
        )),
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// The build cache dir that the caller chose: the last `CARGO_TARGET_DIR`
/// in the given env, as the command sees it, else the `inherited` one. An
/// empty value chooses no dir.
pub(crate) fn chosen_target(
    env: &[(String, String)],
    inherited: Option<OsString>,
) -> Option<PathBuf> {
    let mut chosen = inherited;
    for (key, value) in env {
        if key == "CARGO_TARGET_DIR" {
            chosen = Some(OsString::from(value));
        }
    }
    chosen.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Build tools skip a source whose mtime is not newer than their output. A view
/// shows staged content that can go away again, so the disk mtime alone is too
/// old then. The record keeps, for each path ever staged, its last content in a
/// view and when that content changed. A removed file has no content. A folder
/// that lost an undone file looks changed too, as it does on a disk. Returns
/// the mtimes that the view must show instead of the disk mtimes.
pub(crate) fn view_stamps(
    root: &Path,
    record: &Path,
    spec: &ViewSpec,
) -> Result<Vec<(PathBuf, SystemTime)>, String> {
    let mut seen = read_record(record);
    let mut staged = BTreeMap::new();
    for (path, data) in spec.files() {
        staged.insert(path.as_path(), Some(data));
        seen.entry(path.clone()).or_default();
    }
    for path in spec.removed() {
        staged.insert(path.as_path(), None);
        seen.entry(path.clone()).or_default();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut stamps = Vec::new();
    let mut folders = BTreeMap::new();
    let mut lines = String::new();
    for (path, (hash, changed)) in seen {
        let disk = root.join(&path);
        let content = match staged.get(path.as_path()) {
            Some(data) => data.cloned(),
            // The read of a FIFO blocks until a writer comes.
            None if disk.is_file() => fs::read(&disk).ok(),
            None => None,
        };
        let mut hasher = DefaultHasher::new();
        content.hash(&mut hasher);
        let found = hasher.finish();
        let changed = if found == hash { changed } else { now };
        let shown = UNIX_EPOCH + changed;
        let is_staged = staged.contains_key(path.as_path());
        if content.is_some() && (is_staged || is_older(&disk, shown)) {
            stamps.push((path.clone(), shown));
        }
        if !is_staged
            && !disk.exists()
            && let Some(left) = path.ancestors().skip(1).find(|dir| root.join(dir).is_dir())
        {
            let time = folders.entry(left.to_path_buf()).or_insert(shown);
            *time = shown.max(*time);
        }
        if let Some(path) = path.to_str() {
            let _ = writeln!(lines, "{found} {} {path}", changed.as_nanos());
        }
    }
    folders.retain(|dir, shown| is_older(&root.join(dir), *shown));
    // Last, because a file that a backend adds to a folder changes its time.
    stamps.extend(folders);
    save_record(record, &lines)
        .map_err(|error| format!("cannot write {}: {error}", record.display()))?;
    Ok(stamps)
}

fn is_older(disk: &Path, shown: SystemTime) -> bool {
    fs::metadata(disk)
        .and_then(|meta| meta.modified())
        .is_ok_and(|modified| modified < shown)
}

/// Path to (content hash, time of the last change). A bad line is dropped.
fn read_record(record: &Path) -> BTreeMap<PathBuf, (u64, Duration)> {
    let mut seen = BTreeMap::new();
    for line in fs::read_to_string(record).unwrap_or_default().lines() {
        let mut fields = line.splitn(3, ' ');
        let hash = fields.next().and_then(|field| field.parse().ok());
        let nanos = fields.next().and_then(|field| field.parse().ok());
        let (Some(hash), Some(nanos), Some(path)) = (hash, nanos, fields.next()) else {
            continue;
        };
        seen.insert(PathBuf::from(path), (hash, Duration::from_nanos(nanos)));
    }
    seen
}

fn save_record(record: &Path, lines: &str) -> std::io::Result<()> {
    if let Some(dir) = record.parent() {
        fs::create_dir_all(dir)?;
    }
    let next = record.with_extension("next");
    fs::write(&next, lines)?;
    fs::rename(&next, record)
}

/// ADR-0014 D4: the build cache is on disk, per agent, unless the caller chose
/// one in the given env or in the process env (`inherited`).
pub(crate) fn target_env(
    env: &[(String, String)],
    cache: &Path,
    inherited: Option<OsString>,
) -> Vec<(String, String)> {
    let mut full = env.to_vec();
    if chosen_target(env, inherited).is_none() {
        full.push(("CARGO_TARGET_DIR".into(), cache.display().to_string()));
    }
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tx-common-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn spec(files: &[&str], removed: &[&str]) -> ViewSpec {
        let files = files.iter().map(|path| (path.into(), b"staged".to_vec()));
        let removed = removed.iter().map(PathBuf::from);
        ViewSpec::new(files.collect(), removed.collect(), Vec::new()).unwrap()
    }

    #[test]
    fn an_agent_name_must_stay_one_path_part() {
        assert!(check_agent("w4").is_ok());
        assert!(check_agent("agent-1.x").is_ok());
        for bad in ["", ".", "..", "a/b", "../x", "a\\b", "a\0b"] {
            assert!(check_agent(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_cache_dir_is_the_default_unless_the_caller_chose_one() {
        let cache = Path::new("/repo/.tx/cache/w4/target");
        let want = (
            "CARGO_TARGET_DIR".to_string(),
            "/repo/.tx/cache/w4/target".to_string(),
        );
        assert_eq!(target_env(&[], cache, None), std::slice::from_ref(&want));
        let own = ("CARGO_TARGET_DIR".to_string(), "/mine".to_string());
        assert_eq!(target_env(std::slice::from_ref(&own), cache, None), [own]);
        let inherited = Some(OsString::from("/x"));
        let none: Vec<(String, String)> = Vec::new();
        assert_eq!(target_env(&[], cache, inherited), none);
        let empty = ("CARGO_TARGET_DIR".to_string(), String::new());
        assert_eq!(
            target_env(std::slice::from_ref(&empty), cache, None),
            [empty, want.clone()]
        );
        let other = ("A".to_string(), "b".to_string());
        assert_eq!(
            target_env(std::slice::from_ref(&other), cache, None),
            [other, want]
        );
    }

    #[test]
    fn the_chosen_target_is_the_last_one_in_the_env_else_the_inherited_one() {
        let pair = |value: &str| ("CARGO_TARGET_DIR".to_string(), value.to_string());
        let inherited = || Some(OsString::from("/c"));
        let both = [pair("/a"), pair("/b")];
        assert_eq!(chosen_target(&both, inherited()), Some(PathBuf::from("/b")));
        assert_eq!(chosen_target(&[], inherited()), Some(PathBuf::from("/c")));
        assert_eq!(chosen_target(&[], None), None);
        assert_eq!(chosen_target(&[pair("")], inherited()), None);
        assert_eq!(chosen_target(&[], Some(OsString::new())), None);
    }

    #[test]
    fn a_file_that_left_the_staged_set_still_looks_changed() {
        let dir = scratch("stamps");
        let record = dir.join("view-mtimes");
        fs::write(dir.join("a.rs"), "disk").unwrap();
        let staged = spec(&["a.rs"], &[]);
        let first = view_stamps(&dir, &record, &staged).unwrap();
        assert_eq!(view_stamps(&dir, &record, &staged).unwrap(), first);
        let undone = view_stamps(&dir, &record, &spec(&[], &[])).unwrap();
        assert!(undone[0].1 > first[0].1, "{undone:?} {first:?}");
        assert_eq!(view_stamps(&dir, &record, &spec(&[], &[])).unwrap(), undone);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_removed_file_has_no_stamp_and_looks_changed_when_it_comes_back() {
        let dir = scratch("stamp-removed");
        let record = dir.join("view-mtimes");
        fs::write(dir.join("a.rs"), "disk").unwrap();
        let first = view_stamps(&dir, &record, &spec(&["a.rs"], &[])).unwrap();
        // A stamp would put the disk file back into the Linux view.
        assert_eq!(
            view_stamps(&dir, &record, &spec(&[], &["a.rs"])),
            Ok(vec![])
        );
        let back = view_stamps(&dir, &record, &spec(&[], &[])).unwrap();
        assert!(back[0].1 > first[0].1, "{back:?} {first:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_looks_changed_since_its_last_undone_file() {
        let dir = scratch("stamp-folder");
        let record = dir.join("view-mtimes");
        fs::create_dir(dir.join("sql")).unwrap();
        let both = spec(&["sql/a.sql", "sql/new/b.sql"], &[]);
        view_stamps(&dir, &record, &both).unwrap();
        let first = view_stamps(&dir, &record, &spec(&["sql/a.sql"], &[])).unwrap();
        let last = view_stamps(&dir, &record, &spec(&[], &[])).unwrap();
        assert_eq!((first.len(), last.len()), (2, 1));
        assert_eq!((&first[1].0, &last[0].0), (&"sql".into(), &"sql".into()));
        // The file that was undone last sorts first.
        assert!(last[0].1 > first[1].1, "{last:?} {first:?}");
        assert_eq!(view_stamps(&dir, &record, &spec(&[], &[])).unwrap(), last);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_recorded_path_that_became_a_fifo_does_not_block_the_run() {
        let dir = scratch("stamp-fifo");
        let record = dir.join("view-mtimes");
        view_stamps(&dir, &record, &spec(&["pipe"], &[])).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(dir.join("pipe"))
            .status()
            .expect("run mkfifo");
        assert!(made.success());
        let (sender, receiver) = std::sync::mpsc::channel();
        let root = dir.clone();
        std::thread::spawn(move || {
            let _ = sender.send(view_stamps(&root, &record, &spec(&[], &[])));
        });
        let stamps = receiver.recv_timeout(Duration::from_secs(5));
        assert_eq!(stamps.expect("must not block").unwrap(), []);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_lock_of_the_same_agent_is_refused_at_once() {
        let dir = scratch("lock");
        let path = dir.join("w4.lock");
        let _first = acquire_lock(&path, "w4").unwrap();
        let error = acquire_lock(&path, "w4").unwrap_err();
        assert!(error.contains("already has a run in progress"), "{error}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn locks_of_different_agents_do_not_clash() {
        let dir = scratch("locks");
        let _first = acquire_lock(&dir.join("a.lock"), "a").unwrap();
        assert!(acquire_lock(&dir.join("b.lock"), "b").is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_symlink_under_the_state_dir_is_refused() {
        let dir = scratch("symlink");
        fs::create_dir_all(dir.join(".tx/cache/a")).unwrap();
        assert_eq!(refuse_symlinks(&dir, "a"), Ok(()));
        std::os::unix::fs::symlink("/tmp", dir.join(".tx/cache/a/target")).unwrap();
        let error = refuse_symlinks(&dir, "a").unwrap_err();
        assert!(error.contains("is a symlink"), "{error}");
        fs::remove_dir_all(dir).unwrap();
    }
}
