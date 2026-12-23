use crate::persist::PersistDelta;
use crate::workspace::WorkspaceSnapshot;
use ignore::{WalkBuilder, WalkState};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use tx_domain::protocol::{Event, Response};

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);
const MAX_SYMLINK_DEPTH: usize = 40;

fn is_tool_dir(name: &OsStr) -> bool {
    name == ".git" || name == ".tx"
}

/// Whether `find` and `ls` list the file. A name that is not UTF-8 cannot
/// be a store key or a path argument. A `tx-tmp` file is what a killed
/// commit leaves behind.
fn is_listable(rel: &Path) -> bool {
    let Some(name) = rel.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    rel.to_str().is_some() && !(name.starts_with('.') && name.ends_with(".tx-tmp"))
}

/// A thread's share of a parallel walk. It joins the shared list once, when
/// the thread ends, so the walk takes the lock once per thread, not per file.
struct WalkBatch<'sink> {
    files: Vec<PathBuf>,
    sink: &'sink Mutex<Vec<PathBuf>>,
}

impl Drop for WalkBatch<'_> {
    fn drop(&mut self) {
        let mut sink = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
        sink.append(&mut self.files);
    }
}

/// The files below `root`, as paths below `workspace`, in no set order. A
/// parallel walk is much faster than a serial one on a large tree. It skips
/// `.git` and `.tx` directories without entering them.
fn walk_files(workspace: &Path, root: &Path) -> Vec<PathBuf> {
    let found = Mutex::new(Vec::new());
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        // A .gitignore counts without a .git directory, as in an exported tree.
        .require_git(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(true)
        .parents(true)
        .add_custom_ignore_filename(".rgignore")
        .add_custom_ignore_filename(".fdignore")
        .filter_entry(|entry| entry.depth() == 0 || !is_tool_dir(entry.file_name()));
    builder.build_parallel().run(|| {
        let mut batch = WalkBatch {
            files: Vec::new(),
            sink: &found,
        };
        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return WalkState::Continue;
            }
            if let Ok(rel) = entry.path().strip_prefix(workspace)
                && is_listable(rel)
            {
                batch.files.push(rel.to_path_buf());
            }
            WalkState::Continue
        })
    });
    found.into_inner().unwrap_or_else(PoisonError::into_inner)
}

enum OwnedComponent {
    Prefix(OsString),
    RootDir,
    ParentDir,
    Normal(OsString),
}

fn push_components_front(pending: &mut VecDeque<OwnedComponent>, path: &Path) {
    let mut items = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                items.push(OwnedComponent::Prefix(prefix.as_os_str().to_os_string()));
            }
            Component::RootDir => items.push(OwnedComponent::RootDir),
            Component::CurDir => {}
            Component::ParentDir => items.push(OwnedComponent::ParentDir),
            Component::Normal(segment) => {
                items.push(OwnedComponent::Normal(segment.to_os_string()));
            }
        }
    }
    for item in items.into_iter().rev() {
        pending.push_front(item);
    }
}

fn resolve_path_with_symlinks(root: &Path, raw: &str) -> Result<PathBuf, String> {
    let input = Path::new(raw);
    let mut resolved = if input.is_absolute() {
        PathBuf::new()
    } else {
        root.to_path_buf()
    };
    let mut pending = VecDeque::new();
    push_components_front(&mut pending, input);

    let mut symlink_hops = 0usize;
    while let Some(component) = pending.pop_front() {
        match component {
            OwnedComponent::Prefix(prefix) => resolved.push(prefix),
            OwnedComponent::RootDir => resolved.push(Component::RootDir.as_os_str()),
            OwnedComponent::ParentDir => {
                resolved.pop();
            }
            OwnedComponent::Normal(segment) => {
                let candidate = resolved.join(&segment);
                match fs::symlink_metadata(&candidate) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        symlink_hops += 1;
                        if symlink_hops > MAX_SYMLINK_DEPTH {
                            return Err(format!(
                                "cannot access {raw}: too many levels of symbolic links"
                            ));
                        }
                        let target = fs::read_link(&candidate)
                            .map_err(|err| format!("cannot access {raw}: {err}"))?;
                        if target.is_absolute() {
                            resolved.clear();
                        }
                        push_components_front(&mut pending, &target);
                    }
                    Ok(_) => resolved = candidate,
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        resolved = candidate;
                    }
                    Err(err) => {
                        return Err(format!("cannot access {raw}: {err}"));
                    }
                }
            }
        }
    }
    Ok(resolved)
}

fn canonicalize_existing_prefix(path: &Path, raw: &str) -> Result<PathBuf, String> {
    let mut existing = path.to_path_buf();
    let mut missing_tail = Vec::new();
    loop {
        match fs::canonicalize(&existing) {
            Ok(mut canonical) => {
                for segment in missing_tail.into_iter().rev() {
                    canonical.push(segment);
                }
                return Ok(canonical);
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let Some(file_name) = existing.file_name() else {
                    return Ok(path.to_path_buf());
                };
                missing_tail.push(file_name.to_os_string());
                if !existing.pop() {
                    return Ok(path.to_path_buf());
                }
            }
            Err(err) => {
                return Err(format!("cannot access {raw}: {err}"));
            }
        }
    }
}

/// Resolve a path the user wrote, or refuse a path inside `.tx/`.
pub(crate) fn resolve_user_path(store: &impl FileStore, raw: &str) -> Result<PathBuf, Response> {
    let rel = store
        .resolve_rel_path(raw)
        .map_err(|err| Response::err(3, format!("{err}\n")))?;
    if let Some(refusal) = state_dir_refusal(&rel, raw) {
        return Err(Response::err(2, format!("{refusal}\n")));
    }
    Ok(rel)
}

/// Why `rel` is off limits when it is inside `.tx/`: that directory holds
/// tx's own state, not workspace text.
pub(crate) fn state_dir_refusal(rel: &Path, raw: &str) -> Option<String> {
    rel.starts_with(".tx")
        .then(|| format!("path '{raw}' is inside .tx/, which holds tx's own state"))
}

/// A file under these directories makes Git or the agent host run commands.
/// The match ignores case, because the disk of macOS does.
pub fn is_protected_path(rel: &Path) -> bool {
    rel.components().any(|part| {
        let name = part.as_os_str();
        name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".claude")
    })
}

/// Why tx must not write `rel`. A read of a protected path stays allowed.
pub(crate) fn write_refusal(rel: &Path, raw: &str) -> Option<String> {
    state_dir_refusal(rel, raw).or_else(|| {
        is_protected_path(rel).then(|| {
            format!("tx does not write '{raw}': files in .git/ and .claude/ can run commands")
        })
    })
}

/// A failed `FileStore::write_all_atomic`: the cause and the files that
/// already reached disk.
pub struct WriteAllError {
    pub message: String,
    pub written: Vec<PathBuf>,
}

/// Port abstracting filesystem access so `Workspace` can be tested in memory.
pub trait FileStore: Send + Sync {
    fn root_display(&self) -> String;
    fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String>;
    fn exists(&self, rel: &Path) -> bool;
    fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String>;
    fn read_bytes_capped(
        &self,
        rel: &Path,
        max_bytes: usize,
        nul_sniff_bytes: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let bytes = self.read_bytes(rel)?;
        if bytes.len() > max_bytes {
            return Ok(None);
        }
        let sniff_len = bytes.len().min(nul_sniff_bytes);
        if bytes[..sniff_len].contains(&0) {
            return Ok(None);
        }
        Ok(Some(bytes))
    }
    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String>;
    /// Write all files, each atomically. An implementation may stage every
    /// file before it replaces any target, so a failed staging step changes
    /// nothing. The default writes the files one by one, in order, and has
    /// no modes. `modes` holds the mode of each renamed file; any other file
    /// keeps the mode that it has.
    fn write_all_atomic(
        &self,
        files: &[(PathBuf, Vec<u8>)],
        _modes: &BTreeMap<PathBuf, u32>,
    ) -> Result<(), WriteAllError> {
        let mut written = Vec::new();
        for (rel, bytes) in files {
            if let Err(message) = self.write_atomic(rel, bytes) {
                return Err(WriteAllError { message, written });
            }
            written.push(rel.clone());
        }
        Ok(())
    }
    /// Remove a file. A file that is gone already is not an error.
    fn remove(&self, rel: &Path) -> Result<(), String>;
    /// True when the last name of the user path `raw` is a symlink. The
    /// resolved path of a link names its target.
    fn is_symlink(&self, _raw: &str) -> bool {
        false
    }
    /// The permission bits of a file on disk.
    fn mode(&self, _rel: &Path) -> u32 {
        0o644
    }
    fn list_files(&self, search_roots: &[PathBuf]) -> Vec<PathBuf>;
}

/// Which part of the transaction log `Store::load_snapshot` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogDetail {
    /// Every field except `diff` and `inverse_ops`, which stay empty.
    /// The log is the largest part of the state, and most requests read
    /// neither field.
    Summary,
    /// Every field. `log`, `diff`, `net-diff`, `undo`, the per-tx file
    /// diff and the watch snapshot read the two fields.
    Full,
}

/// Port for the durable workspace state, so a use case does not depend on
/// a database. A request runs `begin`, its loads and writes, then `commit`.
/// A request that never writes runs `begin_read`, its loads, then `commit`.
pub trait Store {
    /// Start a write transaction. It waits while another writer holds the
    /// write lock.
    fn begin(&mut self) -> Result<(), String>;
    /// Start a read transaction. It never waits for the write lock and it
    /// sees one consistent state. Do not call `apply` or `append_events`
    /// in it, because a write there can fail with a stale snapshot.
    fn begin_read(&mut self) -> Result<(), String>;
    /// Make every write since `begin` durable at once.
    fn commit(&mut self) -> Result<(), String>;
    /// Discard every write since `begin`.
    fn rollback(&mut self) -> Result<(), String>;
    /// `None` means that the store holds no workspace state yet.
    fn load_snapshot(&self, log: LogDetail) -> Result<Option<WorkspaceSnapshot>, String>;
    /// As `load_snapshot`, with only the buffers and reads of `paths`.
    fn load_snapshot_of(
        &self,
        log: LogDetail,
        paths: &[PathBuf],
    ) -> Result<Option<WorkspaceSnapshot>, String>;
    /// The paths of the buffer rows that can hold staged edits, and the
    /// number of all buffer rows. A row that this does not list is clean.
    fn dirty_candidates(&self) -> Result<(Vec<PathBuf>, usize), String>;
    /// The newest client sessions, oldest first.
    fn load_client_sessions(&self) -> Result<Vec<(String, serde_json::Value)>, String>;
    /// The number of the newest saved event, or 0 before the first save. A
    /// save needs only this counter, so it loads no snapshot.
    fn state_seq(&self) -> Result<u64, String>;
    /// Write one delta. It needs an open write transaction.
    fn apply(&mut self, delta: &PersistDelta) -> Result<(), String>;
    /// Append events with their sequence numbers. It needs an open write
    /// transaction. The store keeps only the newest events.
    fn append_events(&mut self, events: &[(u64, Event)]) -> Result<(), String>;
}

pub struct OsFileStore {
    root: PathBuf,
}

impl OsFileStore {
    pub fn new(root: &Path) -> Result<Self, String> {
        let canonical = fs::canonicalize(root)
            .map_err(|err| format!("failed to canonicalize root {}: {err}", root.display()))?;
        Ok(Self { root: canonical })
    }

    /// Write a hidden temp file next to the target. The caller must pass it to
    /// `finish` or delete it.
    fn write_temp(
        &self,
        rel: &Path,
        bytes: &[u8],
        renamed_mode: Option<u32>,
    ) -> Result<PathBuf, String> {
        let abs = self.root.join(rel);
        let pid = std::process::id();
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        // The name has no part of the target name, so a long target name
        // cannot push the temp name over the limit of the file system.
        let tmp_name = format!(".tx-{pid}-{seq}.tx-tmp");
        let tmp_path = abs.with_file_name(tmp_name);
        // Create the temp file private, so a 0600 file never has a wider copy.
        let mode = renamed_mode
            .unwrap_or_else(|| fs::metadata(&abs).map_or(0o666, |meta| meta.permissions().mode()));
        let write_err =
            |err: std::io::Error| format!("failed writing temp file for {}: {err}", rel.display());
        // The file of a `create` can be in a directory that does not exist yet.
        if let Some(dir) = tmp_path.parent() {
            fs::create_dir_all(dir).map_err(write_err)?;
        }
        let mut tmp = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp_path)
            .map_err(write_err)?;
        if let Err(err) = tmp.write_all(bytes).and_then(|()| tmp.sync_all()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(write_err(err));
        }
        // Best effort: only root can give a file to another owner. Do it before the
        // mode copy, because a chown clears the setuid bits.
        if let Ok(meta) = fs::metadata(&abs) {
            let _ = std::os::unix::fs::chown(&tmp_path, Some(meta.uid()), Some(meta.gid()));
        }
        let kept = renamed_mode
            .map(fs::Permissions::from_mode)
            .or_else(|| fs::metadata(&abs).ok().map(|meta| meta.permissions()));
        if let Some(kept) = kept
            && let Err(err) = fs::set_permissions(&tmp_path, kept)
        {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "failed preserving permissions for {}: {err}",
                rel.display()
            ));
        }
        Ok(tmp_path)
    }

    /// Rename a temp file from `write_temp` over its target. It deletes the temp
    /// file when the rename fails.
    fn finish(&self, rel: &Path, tmp_path: &Path) -> Result<(), String> {
        let abs = self.root.join(rel);
        if let Err(err) = fs::rename(tmp_path, &abs) {
            let _ = fs::remove_file(tmp_path);
            return Err(format!("failed atomic rename for {}: {err}", rel.display()));
        }
        // Best effort: the rename is done, so a failed sync must not report a failed write.
        if let Some(dir) = abs.parent() {
            let _ = fs::File::open(dir).and_then(|handle| handle.sync_all());
        }
        Ok(())
    }
}

/// The open of a FIFO blocks until a writer comes, and the caller holds the
/// workspace write lock then. A missing file passes, so the read reports it.
fn check_openable(abs: &Path, rel: &Path) -> Result<(), String> {
    match fs::metadata(abs) {
        Ok(meta) if !meta.is_file() => {
            Err(format!("cannot read {}: not a regular file", rel.display()))
        }
        _ => Ok(()),
    }
}

impl FileStore for OsFileStore {
    fn root_display(&self) -> String {
        self.root.display().to_string()
    }

    fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
        if raw.contains(['\n', '\r', '\0']) {
            return Err(format!("path {raw:?} contains invalid control character"));
        }
        let resolved = resolve_path_with_symlinks(&self.root, raw)?;
        let checked = canonicalize_existing_prefix(&resolved, raw)?;
        if !checked.starts_with(&self.root) {
            return Err(format!("path '{raw}' escapes workspace root"));
        }
        checked
            .strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .map_err(|_| format!("path '{raw}' is outside workspace root"))
    }

    fn exists(&self, rel: &Path) -> bool {
        self.root.join(rel).exists()
    }

    fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
        let abs = self.root.join(rel);
        check_openable(&abs, rel)?;
        fs::read(&abs).map_err(|err| format!("cannot read {}: {err}", rel.display()))
    }

    fn read_bytes_capped(
        &self,
        rel: &Path,
        max_bytes: usize,
        nul_sniff_bytes: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let abs = self.root.join(rel);
        check_openable(&abs, rel)?;
        let mut file =
            fs::File::open(&abs).map_err(|err| format!("cannot read {}: {err}", rel.display()))?;
        let meta = file
            .metadata()
            .map_err(|err| format!("cannot read {}: {err}", rel.display()))?;
        let Ok(file_len) = usize::try_from(meta.len()) else {
            return Ok(None);
        };
        if file_len > max_bytes {
            return Ok(None);
        }

        let sniff_cap = nul_sniff_bytes.min(max_bytes);
        let mut bytes = Vec::with_capacity(file_len.min(sniff_cap));
        let sniff_limit = u64::try_from(sniff_cap).unwrap_or(u64::MAX);
        (&mut file)
            .take(sniff_limit)
            .read_to_end(&mut bytes)
            .map_err(|err| format!("cannot read {}: {err}", rel.display()))?;
        if bytes.contains(&0) {
            return Ok(None);
        }

        let remaining_cap = max_bytes.saturating_sub(bytes.len());
        let extra_limit = u64::try_from(remaining_cap.saturating_add(1)).unwrap_or(u64::MAX);
        (&mut file)
            .take(extra_limit)
            .read_to_end(&mut bytes)
            .map_err(|err| format!("cannot read {}: {err}", rel.display()))?;
        if bytes.len() > max_bytes {
            return Ok(None);
        }
        Ok(Some(bytes))
    }

    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
        let tmp_path = self.write_temp(rel, bytes, None)?;
        self.finish(rel, &tmp_path)
    }

    fn write_all_atomic(
        &self,
        files: &[(PathBuf, Vec<u8>)],
        modes: &BTreeMap<PathBuf, u32>,
    ) -> Result<(), WriteAllError> {
        let mut temps = Vec::new();
        for (rel, bytes) in files {
            match self.write_temp(rel, bytes, modes.get(rel).copied()) {
                Ok(tmp_path) => temps.push(tmp_path),
                Err(message) => {
                    for tmp_path in &temps {
                        let _ = fs::remove_file(tmp_path);
                    }
                    return Err(WriteAllError {
                        message,
                        written: Vec::new(),
                    });
                }
            }
        }
        // A new file whose name appears during these renames is one that the
        // file system holds equal to an earlier one, for example by Unicode form.
        let new_files: Vec<bool> = files
            .iter()
            .map(|(rel, _)| fs::symlink_metadata(self.root.join(rel)).is_err())
            .collect();
        let mut written = Vec::new();
        for (((rel, _), tmp_path), is_new) in files.iter().zip(&temps).zip(new_files) {
            let finished = if is_new && fs::symlink_metadata(self.root.join(rel)).is_ok() {
                let _ = fs::remove_file(tmp_path);
                Err(format!("{} appeared during the commit", rel.display()))
            } else {
                self.finish(rel, tmp_path)
            };
            if let Err(message) = finished {
                for rest in &temps[written.len() + 1..] {
                    let _ = fs::remove_file(rest);
                }
                return Err(WriteAllError { message, written });
            }
            written.push(rel.clone());
        }
        Ok(())
    }

    fn remove(&self, rel: &Path) -> Result<(), String> {
        let abs = self.root.join(rel);
        match fs::remove_file(&abs) {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                return Err(format!("cannot remove {}: {err}", rel.display()));
            }
            _ => {}
        }
        // Best effort: the file is gone, so a failed sync must not report a failure.
        if let Some(dir) = abs.parent() {
            let _ = fs::File::open(dir).and_then(|handle| handle.sync_all());
        }
        Ok(())
    }

    fn is_symlink(&self, raw: &str) -> bool {
        fs::symlink_metadata(self.root.join(raw)).is_ok_and(|meta| meta.is_symlink())
    }

    fn mode(&self, rel: &Path) -> u32 {
        fs::metadata(self.root.join(rel)).map_or(0o644, |meta| meta.permissions().mode() & 0o7777)
    }

    fn list_files(&self, search_roots: &[PathBuf]) -> Vec<PathBuf> {
        let roots: Vec<PathBuf> = if search_roots.is_empty() {
            vec![self.root.clone()]
        } else {
            search_roots.iter().map(|rel| self.root.join(rel)).collect()
        };
        let mut out = Vec::new();
        for root in roots {
            // Test the path below the workspace root: a root inside a directory
            // named .tx or .git must still list.
            let below = root.strip_prefix(&self.root).unwrap_or(&root);
            if below.components().any(|comp| is_tool_dir(comp.as_os_str())) {
                continue;
            }
            out.append(&mut walk_files(&self.root, &root));
        }
        // Threads end in any order. Path order is the order of a serial
        // walk that sorts each directory by name, so `find` output stays stable.
        // Roots can overlap, so one file can come from several walks.
        out.sort_unstable();
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{FileStore, OsFileStore, TMP_COUNTER};
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let pid = std::process::id();
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tx-store-test-{label}-{pid}-{seq}"));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn write_all_atomic_creates_missing_parent_directories() {
        let dir = TempDir::new("new-parents");
        let store = OsFileStore::new(dir.path()).expect("init store");
        let files = vec![(PathBuf::from("a/b/new.txt"), b"one\n".to_vec())];
        assert!(store.write_all_atomic(&files, &BTreeMap::new()).is_ok());
        assert_eq!(
            fs::read(dir.path().join("a/b/new.txt")).expect("read"),
            b"one\n"
        );
    }

    #[test]
    fn remove_deletes_the_file_and_accepts_a_missing_one() {
        let dir = TempDir::new("remove");
        let store = OsFileStore::new(dir.path()).expect("init store");
        fs::write(dir.path().join("a.txt"), b"one\n").expect("write");
        fs::create_dir(dir.path().join("sub")).expect("mkdir");
        assert_eq!(store.remove(Path::new("a.txt")), Ok(()));
        assert!(!dir.path().join("a.txt").exists());
        assert_eq!(store.remove(Path::new("a.txt")), Ok(()));
        let err = store.remove(Path::new("sub")).expect_err("a directory");
        assert!(err.starts_with("cannot remove sub"), "{err}");
    }

    #[test]
    fn write_all_atomic_gives_a_renamed_file_its_old_mode() {
        let dir = TempDir::new("renamed-mode");
        let store = OsFileStore::new(dir.path()).expect("init store");
        for mode in [0o600, 0o755, 0o775] {
            let old = PathBuf::from("old.sh");
            fs::write(dir.path().join(&old), b"x\n").expect("write");
            let permissions = fs::Permissions::from_mode(mode);
            fs::set_permissions(dir.path().join(&old), permissions).expect("chmod");
            assert_eq!(store.mode(&old), mode);
            let new = PathBuf::from(format!("sub/{mode}.sh"));
            let modes = BTreeMap::from([(new.clone(), mode)]);
            let files = vec![(new.clone(), b"x\n".to_vec())];
            assert!(store.write_all_atomic(&files, &modes).is_ok());
            assert_eq!(store.mode(&new), mode);
        }
    }

    #[test]
    fn write_all_atomic_accepts_a_file_name_near_the_limit() {
        let dir = TempDir::new("long-name");
        let store = OsFileStore::new(dir.path()).expect("init store");
        let name = format!("{}.txt", "n".repeat(246));
        assert_eq!(name.len(), 250);
        let files = vec![(PathBuf::from(&name), b"one\n".to_vec())];
        assert!(store.write_all_atomic(&files, &BTreeMap::new()).is_ok());
        assert_eq!(fs::read(dir.path().join(&name)).expect("read"), b"one\n");
    }

    #[test]
    fn resolve_rel_path_accepts_valid_relative_path() {
        let dir = TempDir::new("valid-rel");
        fs::create_dir_all(dir.path().join("nested")).expect("create nested dir");
        fs::write(dir.path().join("nested/file.txt"), b"hello").expect("write file");
        let store = OsFileStore::new(dir.path()).expect("init store");

        let resolved = store
            .resolve_rel_path("nested/file.txt")
            .expect("resolve relative path");
        assert_eq!(resolved, PathBuf::from("nested/file.txt"));
    }

    #[test]
    fn resolve_rel_path_rejects_parent_traversal() {
        let dir = TempDir::new("traversal");
        let store = OsFileStore::new(dir.path()).expect("init store");

        let err = store
            .resolve_rel_path("../outside.txt")
            .expect_err("traversal should be rejected");
        assert!(
            err.contains("escapes workspace root"),
            "unexpected error: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rel_path_rejects_escaping_symlink() {
        use std::os::unix::fs::symlink;

        let root_dir = TempDir::new("symlink-root");
        let outside_dir = TempDir::new("symlink-outside");
        let outside_file = outside_dir.path().join("secret.txt");
        fs::write(&outside_file, b"secret").expect("write outside file");

        let link_path = root_dir.path().join("escape.txt");
        symlink(&outside_file, &link_path).expect("create symlink");

        let store = OsFileStore::new(root_dir.path()).expect("init store");
        let err = store
            .resolve_rel_path("escape.txt")
            .expect_err("escaping symlink should be rejected");
        assert!(
            err.contains("escapes workspace root"),
            "unexpected error: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rel_path_rejects_nested_nonexistent_under_escaping_symlink() {
        use std::os::unix::fs::symlink;

        let root_dir = TempDir::new("nested-symlink-root");
        let outside_dir = TempDir::new("nested-symlink-outside");

        let link_path = root_dir.path().join("link");
        symlink(outside_dir.path(), &link_path).expect("create symlink");

        let store = OsFileStore::new(root_dir.path()).expect("init store");
        let err = store
            .resolve_rel_path("link/missing/file.txt")
            .expect_err("nested path under escaping symlink should be rejected");
        assert!(
            err.contains("escapes workspace root"),
            "unexpected error: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rel_path_rejects_dangling_escaping_symlink() {
        use std::os::unix::fs::symlink;

        let root_dir = TempDir::new("dangling-symlink-root");
        let outside_dir = TempDir::new("dangling-symlink-outside");
        let outside_target = outside_dir.path().join("nonexistent");

        let link_path = root_dir.path().join("dangling");
        symlink(&outside_target, &link_path).expect("create dangling symlink");

        let store = OsFileStore::new(root_dir.path()).expect("init store");
        let err = store
            .resolve_rel_path("dangling")
            .expect_err("dangling escaping symlink should be rejected");
        assert!(
            err.contains("escapes workspace root"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn resolve_rel_path_rejects_control_characters() {
        let dir = TempDir::new("control-chars");
        let store = OsFileStore::new(dir.path()).expect("init store");

        for bad in ["bad\npath.txt", "bad\rpath.txt", "bad\0path.txt"] {
            let err = store
                .resolve_rel_path(bad)
                .expect_err("control character in path should be rejected");
            assert!(
                err.contains("control character") || err.contains("invalid"),
                "unexpected error for {bad:?}: {err}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rel_path_accepts_in_root_symlinks() {
        use std::os::unix::fs::symlink;

        let root_dir = TempDir::new("in-root-symlink");
        fs::create_dir_all(root_dir.path().join("sub")).expect("create sub dir");
        fs::write(root_dir.path().join("sub/existing.txt"), b"ok").expect("write file");

        symlink("sub", root_dir.path().join("dir_link")).expect("create dir symlink");
        symlink("sub/future.txt", root_dir.path().join("dangling_in"))
            .expect("create in-root dangling symlink");

        let store = OsFileStore::new(root_dir.path()).expect("init store");
        assert_eq!(
            store
                .resolve_rel_path("dir_link/existing.txt")
                .expect("existing target via in-root symlink"),
            PathBuf::from("sub/existing.txt")
        );
        assert_eq!(
            store
                .resolve_rel_path("dir_link/missing/file.txt")
                .expect("nested nonexistent via in-root symlink"),
            PathBuf::from("sub/missing/file.txt")
        );
        assert_eq!(
            store
                .resolve_rel_path("dangling_in")
                .expect("dangling symlink inside root"),
            PathBuf::from("sub/future.txt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rel_path_rejects_symlink_loop() {
        use std::os::unix::fs::symlink;

        let root_dir = TempDir::new("symlink-loop");
        symlink("loop_b", root_dir.path().join("loop_a")).expect("create loop_a");
        symlink("loop_a", root_dir.path().join("loop_b")).expect("create loop_b");

        let store = OsFileStore::new(root_dir.path()).expect("init store");
        let err = store
            .resolve_rel_path("loop_a")
            .expect_err("symlink loop should be rejected");
        assert!(
            err.contains("too many levels of symbolic links"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn list_files_returns_sorted_paths() {
        let dir = TempDir::new("sorted");
        fs::create_dir_all(dir.path().join("sub")).expect("create sub dir");
        for name in ["c.txt", "a.py", "sub/z.txt", "b.py", "sub/y.txt"] {
            fs::write(dir.path().join(name), b"x").expect("write file");
        }
        let store = OsFileStore::new(dir.path()).expect("init store");

        let listed = store.list_files(&[]);
        let expected: Vec<PathBuf> = ["a.py", "b.py", "c.txt", "sub/y.txt", "sub/z.txt"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(listed, expected);
    }

    #[test]
    fn list_files_lists_each_file_once_when_roots_overlap() {
        let dir = TempDir::new("overlap");
        fs::create_dir_all(dir.path().join("sub")).expect("create sub dir");
        for name in ["a.py", "sub/y.txt", "sub/z.txt"] {
            fs::write(dir.path().join(name), b"x").expect("write file");
        }
        let store = OsFileStore::new(dir.path()).expect("init store");

        let roots: Vec<PathBuf> = ["sub", "sub/y.txt", "a.py"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let expected: Vec<PathBuf> = ["a.py", "sub/y.txt", "sub/z.txt"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(store.list_files(&roots), expected);
    }

    #[test]
    fn list_files_skips_the_temp_file_of_a_killed_commit() {
        let dir = TempDir::new("leftover-tmp");
        fs::write(dir.path().join("a.txt"), b"x").expect("write file");
        fs::write(dir.path().join(".a.txt.4242.0.tx-tmp"), b"half").expect("write temp");
        fs::write(dir.path().join("notes.tx-tmp"), b"mine").expect("write visible file");
        let store = OsFileStore::new(dir.path()).expect("init store");

        let listed = store.list_files(&[]);
        let expected: Vec<PathBuf> = ["a.txt", "notes.tx-tmp"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(listed, expected);
    }

    // The store keys files by a UTF-8 path. A lossy key would merge two
    // names, and a reload could not find the file again.
    #[test]
    fn list_files_skips_a_name_that_is_not_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;
        let dir = TempDir::new("non-utf8");
        fs::write(dir.path().join("a.txt"), b"x").expect("write file");
        let odd = dir.path().join(OsStr::from_bytes(b"caf\xe9.txt"));
        if fs::write(odd, b"y").is_err() {
            // macOS refuses such a name, so only Linux can run this check.
            return;
        }
        let store = OsFileStore::new(dir.path()).expect("init store");

        assert_eq!(store.list_files(&[]), vec![PathBuf::from("a.txt")]);
    }

    #[test]
    fn list_files_works_when_the_root_sits_below_a_dot_tx_directory() {
        let dir = TempDir::new("dot-tx-root");
        let root = dir.path().join(".tx").join("work");
        fs::create_dir_all(root.join(".git")).expect("create root");
        fs::write(root.join("a.txt"), b"x").expect("write file");
        fs::write(root.join(".git").join("config"), b"x").expect("write git file");
        let store = OsFileStore::new(&root).expect("init store");

        assert_eq!(store.list_files(&[]), vec![PathBuf::from("a.txt")]);
    }

    #[test]
    fn list_files_follows_every_common_ignore_file_without_a_git_repo() {
        let dir = TempDir::new("ignores");
        fs::create_dir_all(dir.path().join("sub")).expect("create directory");
        let files = [
            ("keep.rs", "x"),
            ("a.log", "x"),
            ("b.tmp", "x"),
            ("c.bak", "x"),
            ("d.out", "x"),
            ("sub/e.log", "x"),
            ("sub/keep.rs", "x"),
            (".gitignore", "*.log\n"),
            (".ignore", "*.tmp\n"),
            (".rgignore", "*.bak\n"),
            (".fdignore", "*.out\n"),
        ];
        for (name, text) in files {
            fs::write(dir.path().join(name), text).expect("write file");
        }
        let store = OsFileStore::new(dir.path()).expect("init store");

        let listed = store.list_files(&[]);
        let expected: Vec<PathBuf> = [
            ".fdignore",
            ".gitignore",
            ".ignore",
            ".rgignore",
            "keep.rs",
            "sub/keep.rs",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        assert_eq!(listed, expected);
    }

    #[test]
    fn list_files_orders_a_wide_tree_like_a_serial_walk() {
        let dir = TempDir::new("wide");
        let mut expected = Vec::new();
        for directory in ["a", "a-b", "b"] {
            fs::create_dir_all(dir.path().join(directory)).expect("create directory");
            for index in 0..40 {
                let rel = PathBuf::from(directory).join(format!("f{index:02}.txt"));
                fs::write(dir.path().join(&rel), b"x").expect("write file");
                expected.push(rel);
            }
        }
        fs::create_dir_all(dir.path().join(".git/objects")).expect("create git directory");
        fs::write(dir.path().join(".git/objects/x"), b"x").expect("write git file");
        let store = OsFileStore::new(dir.path()).expect("init store");

        // Path order puts a/ before a-b/, as a name-sorted directory walk does.
        expected.sort();
        assert_eq!(store.list_files(&[]), expected);
        assert_eq!(
            store.list_files(&[PathBuf::from(".git")]),
            Vec::<PathBuf>::new()
        );
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_preserves_executable_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("exec-mode");
        let script_rel = Path::new("run.sh");
        let script_abs = dir.path().join(script_rel);
        fs::write(&script_abs, b"#!/bin/sh\necho old\n").expect("write initial script");
        fs::set_permissions(&script_abs, fs::Permissions::from_mode(0o755))
            .expect("set executable permissions");

        let store = OsFileStore::new(dir.path()).expect("init store");
        store
            .write_atomic(script_rel, b"#!/bin/sh\necho new\n")
            .expect("atomic write should succeed");

        let mode = fs::metadata(&script_abs)
            .expect("read updated metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);
        assert_eq!(
            fs::read(&script_abs).expect("read updated script"),
            b"#!/bin/sh\necho new\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_preserves_private_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("private-mode");
        let rel = Path::new(".env");
        let abs = dir.path().join(rel);
        fs::write(&abs, b"A=1\n").expect("write initial file");
        fs::set_permissions(&abs, fs::Permissions::from_mode(0o600)).expect("set mode");

        let store = OsFileStore::new(dir.path()).expect("init store");
        store.write_atomic(rel, b"A=2\n").expect("atomic write");

        let mode = fs::metadata(&abs).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read(&abs).expect("read"), b"A=2\n");
        let leftovers = fs::read_dir(dir.path())
            .expect("read dir")
            .filter(|entry| {
                entry
                    .as_ref()
                    .is_ok_and(|entry| entry.path().extension().is_some_and(|ext| ext == "tx-tmp"))
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_splits_a_hard_link_and_keeps_owner() {
        use std::os::unix::fs::MetadataExt;

        let dir = TempDir::new("hard-link");
        let rel = Path::new("a.txt");
        let abs = dir.path().join(rel);
        let other = dir.path().join("b.txt");
        fs::write(&abs, b"old\n").expect("write initial file");
        fs::hard_link(&abs, &other).expect("hard link");
        let before = fs::metadata(&abs).expect("metadata");

        let store = OsFileStore::new(dir.path()).expect("init store");
        store.write_atomic(rel, b"new\n").expect("atomic write");

        let after = fs::metadata(&abs).expect("metadata");
        assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
        assert_eq!(fs::read(&abs).expect("read"), b"new\n");
        // Documented in docs/limits.md: the rename gives the target a new inode.
        assert_eq!(fs::read(&other).expect("read"), b"old\n");
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_does_not_follow_planted_temp_symlink() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new("tmp-symlink");
        let victim_dir = TempDir::new("tmp-symlink-victim");
        let victim = victim_dir.path().join("victim.txt");
        fs::write(&victim, b"secret").expect("write victim");
        let rel = Path::new("target.txt");
        fs::write(dir.path().join(rel), b"old").expect("write target");

        // Plant links at every temp name the next writes can pick.
        let pid = std::process::id();
        let first = TMP_COUNTER.load(Ordering::Relaxed);
        for seq in first..first + 200 {
            let link = dir.path().join(format!(".tx-{pid}-{seq}.tx-tmp"));
            symlink(&victim, link).expect("plant symlink");
        }

        let store = OsFileStore::new(dir.path()).expect("init store");
        let result = store.write_atomic(rel, b"new");

        assert_eq!(fs::read(&victim).expect("read victim"), b"secret");
        if result.is_ok() {
            assert_eq!(fs::read(dir.path().join(rel)).expect("read target"), b"new");
        }
    }

    #[test]
    fn exists_reflects_file_presence_on_disk() {
        let dir = TempDir::new("exists");
        let file_rel = Path::new("present.txt");
        let file_abs = dir.path().join(file_rel);
        fs::write(&file_abs, b"data").expect("write file");

        let store = OsFileStore::new(dir.path()).expect("init store");
        assert!(store.exists(file_rel));
        assert!(!store.exists(Path::new("absent.txt")));

        fs::remove_file(&file_abs).expect("remove file");
        assert!(!store.exists(file_rel));
    }

    #[test]
    fn read_bytes_capped_rejects_oversized_and_binary_prefix_files() {
        let dir = TempDir::new("capped-read");
        fs::write(dir.path().join("ok.txt"), b"hello world\n").expect("write ok file");
        fs::write(dir.path().join("at_cap.txt"), b"1234567890123456").expect("write cap file");
        fs::write(dir.path().join("too_big.txt"), b"12345678901234567").expect("write big file");
        fs::write(dir.path().join("bin.dat"), b"abc\0defghijklmno").expect("write bin file");

        let store = OsFileStore::new(dir.path()).expect("init store");

        assert_eq!(
            store
                .read_bytes_capped(Path::new("ok.txt"), 16, 8)
                .expect("read ok"),
            Some(b"hello world\n".to_vec())
        );
        assert_eq!(
            store
                .read_bytes_capped(Path::new("at_cap.txt"), 16, 8)
                .expect("read at cap"),
            Some(b"1234567890123456".to_vec())
        );
        assert_eq!(
            store
                .read_bytes_capped(Path::new("too_big.txt"), 16, 8)
                .expect("read oversized"),
            None
        );
        assert_eq!(
            store
                .read_bytes_capped(Path::new("bin.dat"), 16, 8)
                .expect("read binary"),
            None
        );
    }

    // NFC and NFD spellings of one name are one file on APFS.
    #[cfg(target_os = "macos")]
    #[test]
    fn write_all_atomic_refuses_two_new_paths_that_are_one_file() {
        let dir = TempDir::new("unicode-twin");
        let store = OsFileStore::new(dir.path()).expect("init store");
        let composed = PathBuf::from("\u{e9}.txt");
        let files = vec![
            (composed.clone(), b"one\n".to_vec()),
            (PathBuf::from("e\u{301}.txt"), b"two\n".to_vec()),
        ];
        let err = store
            .write_all_atomic(&files, &BTreeMap::new())
            .expect_err("twin must fail");
        assert_eq!(err.written, vec![composed.clone()]);
        assert_eq!(fs::read(dir.path().join(composed)).expect("read"), b"one\n");
    }

    #[test]
    fn read_bytes_capped_refuses_a_fifo_without_blocking() {
        let dir = TempDir::new("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(dir.path().join("pipe"))
            .status()
            .expect("run mkfifo");
        assert!(made.success());
        let store = OsFileStore::new(dir.path()).expect("init store");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(store.read_bytes_capped(Path::new("pipe"), 16, 8));
        });
        let read = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the read must not block");
        assert!(
            read.expect_err("a fifo is no file")
                .contains("not a regular file")
        );
    }

    fn is_case_insensitive_fs(dir: &Path) -> bool {
        let probe = dir.join("CaseProbe.txt");
        fs::write(&probe, b"probe").expect("write case probe");
        let insensitive = dir.join("caseprobe.txt").exists();
        let _ = fs::remove_file(&probe);
        insensitive
    }

    #[test]
    fn resolve_rel_path_canonicalizes_case_on_case_insensitive_fs() {
        let dir = TempDir::new("case-canon");
        if !is_case_insensitive_fs(dir.path()) {
            return;
        }
        fs::create_dir_all(dir.path().join("SubDir")).expect("create subdir");
        fs::write(dir.path().join("Demo.txt"), b"hello").expect("write demo");
        let store = OsFileStore::new(dir.path()).expect("init store");

        assert_eq!(
            store.resolve_rel_path("Demo.txt").expect("exact case"),
            PathBuf::from("Demo.txt")
        );
        assert_eq!(
            store.resolve_rel_path("demo.txt").expect("different case"),
            PathBuf::from("Demo.txt")
        );
        assert_eq!(
            store
                .resolve_rel_path("subdir/new.txt")
                .expect("nonexistent child under differently-cased dir"),
            PathBuf::from("SubDir/new.txt")
        );
    }

    #[test]
    fn resolve_rel_path_accepts_mismatched_case_absolute_root() {
        let dir = TempDir::new("case-abs-root");
        if !is_case_insensitive_fs(dir.path()) {
            return;
        }
        let workspace = dir.path().join("MyWorkspace");
        fs::create_dir_all(&workspace).expect("create workspace dir");
        fs::write(workspace.join("Demo.txt"), b"hello").expect("write demo");
        let store = OsFileStore::new(&workspace).expect("init store");

        let mismatched_root = store.root_display().replace("MyWorkspace", "myworkspace");
        let raw_abs = format!("{mismatched_root}/demo.txt");
        assert_eq!(
            store
                .resolve_rel_path(&raw_abs)
                .expect("mismatched root case should resolve"),
            PathBuf::from("Demo.txt")
        );
    }
}
