//! Copy-on-write overlay: a read-only lower directory plus an in-memory upper layer.
//!
//! Path based: "" is the root and "a/b" is a path below it, so no protocol is
//! needed to test it. A backend wraps it. The lower directory is never written.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use tx_domain::view::ViewSpec;

pub const ROOT_ID: u64 = 1;

/// Largest file the in-memory upper layer holds. A write, truncate or copy-up
/// past it fails with `TooBig` instead of aborting `tx` on allocation.
const MAX_FILE: u64 = 1 << 30;

/// Largest total of file bytes in the upper layer. Past it a write fails
/// with `NoSpace`, as on a full disk, before `tx` drives the machine into swap.
// shortcut: one fixed budget for every run, make it configurable when a repository needs more.
const MAX_TOTAL: u64 = if cfg!(test) { 1 << 20 } else { 4 << 30 };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotFound,
    Exists,
    NotDir,
    IsDir,
    NotEmpty,
    Invalid,
    /// A directory with lower content cannot move; the caller copies instead.
    XDev,
    NotSupported,
    Io,
    /// A file would grow past `MAX_FILE`.
    TooBig,
    /// The upper layer would hold more than `MAX_TOTAL` bytes.
    NoSpace,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ts {
    pub sec: i64,
    pub nsec: i64,
}

impl Ts {
    #[must_use]
    pub fn now() -> Self {
        Self::from(SystemTime::now())
    }
}

impl From<SystemTime> for Ts {
    fn from(time: SystemTime) -> Self {
        let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        Self {
            sec: i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
            nsec: i64::from(since.subsec_nanos()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub id: u64,
    pub kind: Kind,
    pub mode: u32,
    pub nlink: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub atime: Ts,
    pub mtime: Ts,
    pub ctime: Ts,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SetAttr {
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub size: Option<u64>,
    pub atime: Option<Ts>,
    pub mtime: Option<Ts>,
}

#[derive(Clone)]
enum Upper {
    File { data: Vec<u8>, attr: Attr },
    Dir { attr: Attr, opaque: bool },
    Symlink { target: Vec<u8>, attr: Attr },
    Whiteout,
}

impl Upper {
    fn attr_mut(&mut self) -> Option<&mut Attr> {
        match self {
            Upper::File { attr, .. } | Upper::Dir { attr, .. } | Upper::Symlink { attr, .. } => {
                Some(attr)
            }
            Upper::Whiteout => None,
        }
    }
}

type Map = BTreeMap<String, Upper>;

#[derive(Default)]
struct State {
    upper: Map,
    by_path: BTreeMap<String, u64>,
    by_id: HashMap<u64, String>,
    next_id: u64,
    /// File bytes held in `upper`.
    bytes: u64,
}

impl State {
    fn id(&mut self, path: &str) -> u64 {
        if let Some(&id) = self.by_path.get(path) {
            return id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.by_path.insert(path.to_string(), id);
        self.by_id.insert(id, path.to_string());
        id
    }

    /// Ids follow their entries when a subtree moves from `from` to `to`.
    fn move_ids(&mut self, from: &str, to: &str) {
        let mut old = keys_below(&self.by_path, from);
        old.extend(self.by_path.contains_key(from).then(|| from.to_string()));
        for key in old {
            if let Some(id) = self.by_path.remove(&key) {
                let renamed = format!("{to}{}", &key[from.len()..]);
                self.by_path.insert(renamed.clone(), id);
                self.by_id.insert(id, renamed);
            }
        }
    }

    fn forget(&mut self, path: &str) {
        let mut gone = keys_below(&self.by_path, path);
        gone.extend(self.by_path.contains_key(path).then(|| path.to_string()));
        for key in gone {
            if let Some(id) = self.by_path.remove(&key) {
                self.by_id.remove(&id);
            }
        }
    }

    /// Counts `more` file bytes, or refuses them past `MAX_TOTAL`.
    fn charge(&mut self, more: u64) -> Result<()> {
        let total = self.bytes.saturating_add(more);
        if total > MAX_TOTAL {
            return Err(Error::NoSpace);
        }
        self.bytes = total;
        Ok(())
    }

    fn release(&mut self, freed: u64) {
        self.bytes = self.bytes.saturating_sub(freed);
    }
}

pub struct Overlay {
    lower: PathBuf,
    hidden: Vec<String>,
    owner: (u32, u32), // uid/gid of new entries: the lower root's owner
    /// The lower disk takes two spellings of a name as one file.
    folds: bool,
    listings: Mutex<HashMap<PathBuf, Listing>>,
    state: Mutex<State>,
}

#[must_use]
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

#[must_use]
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// True when key is strictly below path.
fn under(key: &str, path: &str) -> bool {
    (path.is_empty() && !key.is_empty())
        || (key.len() > path.len() && key.starts_with(path) && key.as_bytes()[path.len()] == b'/')
}

fn check_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// True when the disk of `lower` ignores case, told by one name in it.
fn ignores_case(lower: &Path) -> bool {
    let Ok(entries) = fs::read_dir(lower) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let upper = name.to_ascii_uppercase();
        let swapped = if upper == name {
            name.to_ascii_lowercase()
        } else {
            upper
        };
        if swapped == name {
            continue;
        }
        let inode = |name: &str| fs::symlink_metadata(lower.join(name)).map(|meta| meta.ino());
        return matches!((inode(&name), inode(&swapped)), (Ok(one), Ok(two)) if one == two);
    }
    false
}

/// The names of one directory, as of its mtime.
type Listing = (SystemTime, BTreeSet<OsString>);

fn attr_from(meta: &fs::Metadata) -> Attr {
    let file_type = meta.file_type();
    let kind = if file_type.is_dir() {
        Kind::Dir
    } else if file_type.is_symlink() {
        Kind::Symlink
    } else if file_type.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    Attr {
        id: 0,
        kind,
        mode: meta.mode() & 0o7777,
        nlink: u32::try_from(meta.nlink()).unwrap_or(u32::MAX),
        uid: meta.uid(),
        gid: meta.gid(),
        size: meta.size(),
        atime: Ts {
            sec: meta.atime(),
            nsec: meta.atime_nsec(),
        },
        mtime: Ts {
            sec: meta.mtime(),
            nsec: meta.mtime_nsec(),
        },
        ctime: Ts {
            sec: meta.ctime(),
            nsec: meta.ctime_nsec(),
        },
    }
}

/// Keys strictly below `path`, found by range instead of a scan of the map.
fn keys_below<V>(map: &BTreeMap<String, V>, path: &str) -> Vec<String> {
    if path.is_empty() {
        return map.keys().filter(|key| !key.is_empty()).cloned().collect();
    }
    // '0' is the byte after '/': the range holds exactly the keys that start with "path/".
    map.range(format!("{path}/")..format!("{path}0"))
        .map(|(key, _)| key.clone())
        .collect()
}

fn file_size(entry: &Upper) -> u64 {
    match entry {
        Upper::File { data, .. } => data.len() as u64,
        _ => 0,
    }
}

/// Sets path, dropping whatever the upper layer had below it. Returns the
/// file bytes that left the layer.
fn put(upper: &mut Map, path: &str, entry: Upper) -> u64 {
    let mut freed = 0;
    for key in keys_below(upper, path) {
        freed += upper.remove(&key).map_or(0, |old| file_size(&old));
    }
    if let Some(old) = upper.insert(path.to_string(), entry) {
        freed += file_size(&old);
    }
    freed
}

fn is_dir(attr: &Attr) -> bool {
    attr.kind == Kind::Dir
}

impl Overlay {
    /// Staged files of the spec load into the upper layer; its removed files and hidden
    /// names are absent.
    pub fn new(lower: &Path, spec: &ViewSpec) -> io::Result<Self> {
        let meta = fs::metadata(lower)?;
        if !meta.is_dir() {
            return Err(io::Error::other("lower is not a directory"));
        }
        let mut state = State {
            next_id: ROOT_ID + 1,
            ..State::default()
        };
        state.by_path.insert(String::new(), ROOT_ID);
        state.by_id.insert(ROOT_ID, String::new());
        let overlay = Self {
            lower: lower.to_path_buf(),
            hidden: spec.hidden().to_vec(),
            folds: ignores_case(lower),
            listings: Mutex::default(),
            owner: (meta.uid(), meta.gid()),
            state: Mutex::new(state),
        };
        let utf8 = |path: &'_ Path| {
            path.to_str()
                .map(str::to_string)
                .ok_or_else(|| io::Error::other("view path is not UTF-8"))
        };
        {
            let mut state = overlay.lock();
            for path in spec.removed() {
                overlay.drop_entry(&mut state, &utf8(path)?);
            }
            for (path, data) in spec.files() {
                overlay.stage(&mut state, &utf8(path)?, data)?;
            }
            for (path, mode) in spec.modes() {
                if let Some(Upper::File { attr, .. }) = state.upper.get_mut(&utf8(path)?) {
                    attr.mode = *mode;
                }
            }
        }
        Ok(overlay)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("overlay lock poisoned")
    }

    fn stage(&self, state: &mut State, rel: &str, data: &[u8]) -> io::Result<()> {
        let mut dir = String::new();
        let parts: Vec<&str> = rel.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            dir = join(&dir, part);
            match self.attr_of(&state.upper, &dir) {
                Ok(attr) if is_dir(&attr) => {}
                Ok(_) => {
                    return Err(io::Error::other(format!(
                        "staged path {rel} crosses a non-directory"
                    )));
                }
                Err(_) => {
                    let attr = self.new_attr(Kind::Dir, 0o755, 0);
                    let entry = Upper::Dir {
                        attr,
                        opaque: false,
                    };
                    let freed = put(&mut state.upper, &dir, entry);
                    state.release(freed);
                }
            }
        }
        let mut attr = self.new_attr(Kind::File, 0o644, data.len() as u64);
        match self.attr_of(&state.upper, rel) {
            Ok(old) if old.kind == Kind::File => attr.mode = old.mode,
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "staged path {rel} replaces a non-file"
                )));
            }
            Err(_) => {}
        }
        state
            .charge(data.len() as u64)
            .map_err(|_| io::Error::other("the staged files are larger than a view holds"))?;
        let entry = Upper::File {
            data: data.to_vec(),
            attr,
        };
        let freed = put(&mut state.upper, rel, entry);
        state.release(freed);
        Ok(())
    }

    /// The lower entry at path, unless hidden or an upper whiteout, non-dir or opaque dir
    /// above it covers it. An upper entry at path itself is not considered.
    fn lower_meta(&self, upper: &Map, path: &str) -> Option<fs::Metadata> {
        let top = path.split('/').next().unwrap_or("");
        if !path.is_empty() && self.hidden.iter().any(|name| name == top) {
            return None;
        }
        let mut above = path;
        while !above.is_empty() {
            above = parent(above);
            if !matches!(
                upper.get(above),
                None | Some(Upper::Dir { opaque: false, .. })
            ) {
                return None;
            }
        }
        let real = self.lower.join(path);
        let meta = fs::symlink_metadata(&real).ok()?;
        // The client treats the view as case-sensitive. Another spelling must not
        // reach the disk file past a staged edit or a hidden name.
        let found = !self.folds || path.is_empty() || self.stored_as(&real, &meta);
        found.then_some(meta)
    }

    /// True when the disk stores exactly the last name of `path`, which exists.
    fn stored_as(&self, path: &Path, meta: &fs::Metadata) -> bool {
        let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
            return true;
        };
        // realpath follows a link, and of a hard link it can give any name.
        let one_name = !meta.is_symlink() && (meta.is_dir() || meta.nlink() == 1);
        if one_name {
            return fs::canonicalize(path).is_ok_and(|real| real.file_name() == Some(name));
        }
        // A directory of links is read once, not once for each link.
        let Ok(changed) = fs::metadata(dir).and_then(|meta| meta.modified()) else {
            return false;
        };
        let mut listings = self.listings.lock().expect("listing lock poisoned");
        let listing = listings
            .entry(dir.to_path_buf())
            .or_insert_with(|| (UNIX_EPOCH, BTreeSet::new()));
        if listing.0 != changed {
            let Ok(entries) = fs::read_dir(dir) else {
                return false;
            };
            let names = entries.flatten().map(|entry| entry.file_name()).collect();
            *listing = (changed, names);
        }
        listing.1.contains(name)
    }

    fn attr_of(&self, upper: &Map, path: &str) -> Result<Attr> {
        match upper.get(path) {
            Some(Upper::Whiteout) => Err(Error::NotFound),
            Some(
                Upper::File { attr, .. } | Upper::Dir { attr, .. } | Upper::Symlink { attr, .. },
            ) => Ok(attr.clone()),
            None => self
                .lower_meta(upper, path)
                .map(|meta| attr_from(&meta))
                .ok_or(Error::NotFound),
        }
    }

    fn require_dir(&self, upper: &Map, path: &str) -> Result<()> {
        if is_dir(&self.attr_of(upper, path)?) {
            Ok(())
        } else {
            Err(Error::NotDir)
        }
    }

    /// Names in `dir` from both layers, before any is checked to exist.
    fn raw_names(&self, upper: &Map, dir: &str) -> Result<BTreeSet<String>> {
        self.require_dir(upper, dir)?;
        let mut names: BTreeSet<String> = keys_below(upper, dir)
            .into_iter()
            .filter(|key| parent(key) == dir)
            .map(|key| key.rsplit('/').next().unwrap_or(&key).to_string())
            .collect();
        let opaque = matches!(upper.get(dir), Some(Upper::Dir { opaque: true, .. }));
        if !opaque
            && self.lower_meta(upper, dir).is_some()
            && let Ok(entries) = fs::read_dir(self.lower.join(dir))
        {
            names.extend(
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok()),
            );
        }
        Ok(names)
    }

    /// Merged listing, sorted by name.
    fn children(&self, upper: &Map, dir: &str) -> Result<Vec<(String, Attr)>> {
        Ok(self
            .raw_names(upper, dir)?
            .into_iter()
            .filter_map(|name| {
                self.attr_of(upper, &join(dir, &name))
                    .ok()
                    .map(|attr| (name, attr))
            })
            .collect())
    }

    /// The names in `dir`, sorted, without a check that each one exists: a
    /// hidden or removed name fails `getattr`. A caller that pages through a
    /// listing reads the attributes of one page, not of the whole directory.
    pub fn names(&self, dir: &str) -> Result<Vec<String>> {
        let state = self.lock();
        Ok(self.raw_names(&state.upper, dir)?.into_iter().collect())
    }

    /// The id of path, stable for the process lifetime until the entry is removed.
    pub fn id(&self, path: &str) -> u64 {
        self.lock().id(path)
    }

    /// `NotFound` for ids whose path is gone.
    pub fn path(&self, id: u64) -> Result<String> {
        self.lock().by_id.get(&id).cloned().ok_or(Error::NotFound)
    }

    pub fn getattr(&self, path: &str) -> Result<Attr> {
        let mut state = self.lock();
        let mut attr = self.attr_of(&state.upper, path)?;
        attr.id = state.id(path);
        Ok(attr)
    }

    pub fn lookup(&self, dir: &str, name: &str) -> Result<String> {
        let state = self.lock();
        self.require_dir(&state.upper, dir)?;
        let path = match name {
            "." => dir.to_string(),
            ".." => parent(dir).to_string(),
            _ => {
                check_name(name)?;
                join(dir, name)
            }
        };
        self.attr_of(&state.upper, &path)?;
        Ok(path)
    }

    /// Returns (bytes, eof). Lower files are read straight from disk.
    pub fn read(&self, path: &str, offset: u64, count: usize) -> Result<(Vec<u8>, bool)> {
        let state = self.lock();
        if let Some(entry) = state.upper.get(path) {
            return match entry {
                Upper::File { data, .. } => {
                    let start = usize::try_from(offset)
                        .unwrap_or(usize::MAX)
                        .min(data.len());
                    let end = start.saturating_add(count).min(data.len());
                    Ok((data[start..end].to_vec(), end == data.len()))
                }
                Upper::Dir { .. } => Err(Error::IsDir),
                Upper::Symlink { .. } => Err(Error::Invalid),
                Upper::Whiteout => Err(Error::NotFound),
            };
        }
        let meta = self.lower_meta(&state.upper, path).ok_or(Error::NotFound)?;
        // The disk read holds no lock: one cold read must not stall every other call.
        drop(state);
        if meta.is_dir() {
            return Err(Error::IsDir);
        }
        if !meta.is_file() {
            return Err(Error::Invalid);
        }
        let mut file = fs::File::open(self.lower.join(path)).map_err(|_| Error::Io)?;
        file.seek(SeekFrom::Start(offset)).map_err(|_| Error::Io)?;
        let mut buf = Vec::new();
        file.take(count as u64)
            .read_to_end(&mut buf)
            .map_err(|_| Error::Io)?;
        let eof = offset + buf.len() as u64 >= meta.len();
        Ok((buf, eof))
    }

    pub fn readlink(&self, path: &str) -> Result<Vec<u8>> {
        let state = self.lock();
        match state.upper.get(path) {
            Some(Upper::Symlink { target, .. }) => Ok(target.clone()),
            Some(Upper::Whiteout) => Err(Error::NotFound),
            Some(_) => Err(Error::Invalid),
            None => {
                let meta = self.lower_meta(&state.upper, path).ok_or(Error::NotFound)?;
                if !meta.file_type().is_symlink() {
                    return Err(Error::Invalid);
                }
                let target = fs::read_link(self.lower.join(path)).map_err(|_| Error::Io)?;
                Ok(target.into_os_string().into_vec())
            }
        }
    }

    /// Makes sure path lives in the upper layer, copying a lower entry up whole.
    /// A lower file is read without the lock: one big copy must not stall
    /// every other call.
    fn copy_up<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        path: &str,
    ) -> Result<MutexGuard<'a, State>> {
        if !state.upper.contains_key(path) {
            let meta = self.lower_meta(&state.upper, path).ok_or(Error::NotFound)?;
            let (lower_path, mut attr) = (self.lower.join(path), attr_from(&meta));
            let entry = if meta.is_dir() {
                Upper::Dir {
                    attr,
                    opaque: false,
                }
            } else if meta.file_type().is_symlink() {
                let target = fs::read_link(&lower_path).map_err(|_| Error::Io)?;
                Upper::Symlink {
                    target: target.into_os_string().into_vec(),
                    attr,
                }
            } else if meta.is_file() {
                if meta.len() > MAX_FILE {
                    return Err(Error::TooBig);
                }
                drop(state);
                let data = fs::read(&lower_path).map_err(|_| Error::Io)?;
                state = self.lock();
                attr.size = data.len() as u64;
                Upper::File { data, attr }
            } else {
                return Err(Error::NotSupported);
            };
            // Another call can copy up or remove path while the lock is free.
            if !state.upper.contains_key(path) && self.lower_meta(&state.upper, path).is_some() {
                state.charge(file_size(&entry))?;
                state.upper.insert(path.to_string(), entry);
            }
        }
        match state.upper.get(path) {
            Some(Upper::Whiteout) | None => Err(Error::NotFound),
            Some(_) => Ok(state),
        }
    }

    /// Sets the attributes of the upper entry at path. A size change charges
    /// or releases the bytes that it adds or drops.
    fn apply(state: &mut State, path: &str, set: &SetAttr) -> Result<Attr> {
        let now = Ts::now();
        if let Some(size) = set.size {
            if size > MAX_FILE {
                return Err(Error::TooBig);
            }
            let len = usize::try_from(size).map_err(|_| Error::Invalid)?;
            let old = match state.upper.get(path) {
                Some(Upper::File { data, .. }) => data.len() as u64,
                Some(Upper::Dir { .. }) => return Err(Error::IsDir),
                _ => return Err(Error::Invalid),
            };
            if size > old {
                state.charge(size - old)?;
            } else {
                state.release(old - size);
            }
            if let Some(Upper::File { data, attr }) = state.upper.get_mut(path) {
                data.resize(len, 0);
                (attr.size, attr.mtime) = (size, now);
            }
        }
        let attr = state
            .upper
            .get_mut(path)
            .and_then(Upper::attr_mut)
            .ok_or(Error::NotFound)?;
        if let Some(mode) = set.mode {
            attr.mode = mode & 0o7777;
        }
        if let Some(uid) = set.uid {
            attr.uid = uid;
        }
        if let Some(gid) = set.gid {
            attr.gid = gid;
        }
        if let Some(atime) = set.atime {
            attr.atime = atime;
        }
        if let Some(mtime) = set.mtime {
            attr.mtime = mtime;
        }
        attr.ctime = now;
        Ok(attr.clone())
    }

    pub fn setattr(&self, path: &str, set: &SetAttr) -> Result<Attr> {
        let mut state = self.copy_up(self.lock(), path)?;
        let mut attr = Self::apply(&mut state, path, set)?;
        attr.id = state.id(path);
        Ok(attr)
    }

    /// Shows each path with its mtime. A path that the view does not hold is
    /// skipped: the record keeps names that the disk can rename or drop.
    pub fn stamp(&self, stamps: &[(PathBuf, SystemTime)]) -> std::result::Result<(), String> {
        for (path, mtime) in stamps {
            let set = SetAttr {
                mtime: Some(Ts::from(*mtime)),
                ..SetAttr::default()
            };
            let path = path.to_str().ok_or("view path is not UTF-8")?;
            match self.setattr(path, &set) {
                Ok(_) | Err(Error::NotFound) => {}
                Err(error) => return Err(format!("cannot set the mtime of {path}: {error:?}")),
            }
        }
        Ok(())
    }

    pub fn write(&self, path: &str, offset: u64, buf: &[u8]) -> Result<Attr> {
        let mut state = self.copy_up(self.lock(), path)?;
        let old = match state.upper.get(path) {
            Some(Upper::File { data, .. }) => data.len(),
            Some(Upper::Dir { .. }) => return Err(Error::IsDir),
            _ => return Err(Error::Invalid),
        };
        // A zero-length write changes nothing (POSIX does not extend the file for it).
        let span = if buf.is_empty() {
            None
        } else {
            let start = usize::try_from(offset).map_err(|_| Error::Invalid)?;
            let end = start.checked_add(buf.len()).ok_or(Error::Invalid)?;
            if end as u64 > MAX_FILE {
                return Err(Error::TooBig);
            }
            state.charge(end.saturating_sub(old) as u64)?;
            Some((start, end))
        };
        let id = state.id(path);
        let Some(Upper::File { data, attr }) = state.upper.get_mut(path) else {
            return Err(Error::Invalid);
        };
        if let Some((start, end)) = span {
            if end > data.len() {
                data.resize(end, 0);
            }
            data[start..end].copy_from_slice(buf);
            let now = Ts::now();
            (attr.size, attr.mtime, attr.ctime) = (data.len() as u64, now, now);
        }
        let mut attr = attr.clone();
        attr.id = id;
        Ok(attr)
    }

    /// Namespace change in dir: bump its mtime so clients drop cached listings.
    fn touch(&self, state: &mut State, dir: &str) {
        if !state.upper.contains_key(dir)
            && let Some(meta) = self.lower_meta(&state.upper, dir)
            && meta.is_dir()
        {
            let attr = attr_from(&meta);
            let entry = Upper::Dir {
                attr,
                opaque: false,
            };
            state.upper.insert(dir.to_string(), entry);
        }
        if let Some(Upper::Dir { attr, .. }) = state.upper.get_mut(dir) {
            let now = Ts::now();
            (attr.mtime, attr.ctime) = (now, now);
        }
    }

    fn new_attr(&self, kind: Kind, mode: u32, size: u64) -> Attr {
        let now = Ts::now();
        Attr {
            id: 0,
            kind,
            mode,
            nlink: if kind == Kind::Dir { 2 } else { 1 },
            uid: self.owner.0,
            gid: self.owner.1,
            size,
            atime: now,
            mtime: now,
            ctime: now,
        }
    }

    /// Shared by create/mkdir/symlink: the parent must be a dir and path must not exist.
    fn add(&self, path: &str, mut entry: Upper) -> Result<Attr> {
        let mut state = self.lock();
        check_name(path.rsplit('/').next().unwrap_or(path))?;
        self.require_dir(&state.upper, parent(path))?;
        if self.attr_of(&state.upper, path).is_ok() {
            return Err(Error::Exists);
        }
        let mut attr = entry.attr_mut().ok_or(Error::Invalid)?.clone();
        let freed = put(&mut state.upper, path, entry);
        state.release(freed);
        self.touch(&mut state, parent(path));
        attr.id = state.id(path);
        Ok(attr)
    }

    /// Exclusive create of an empty file.
    pub fn create(&self, path: &str, mode: u32) -> Result<Attr> {
        let attr = self.new_attr(Kind::File, mode & 0o7777, 0);
        self.add(
            path,
            Upper::File {
                data: Vec::new(),
                attr,
            },
        )
    }

    pub fn mkdir(&self, path: &str, mode: u32) -> Result<Attr> {
        // Opaque: path is absent from the view, so any lower dir there must stay hidden.
        let attr = self.new_attr(Kind::Dir, mode & 0o7777, 0);
        self.add(path, Upper::Dir { attr, opaque: true })
    }

    pub fn symlink(&self, path: &str, target: &[u8]) -> Result<Attr> {
        let attr = self.new_attr(Kind::Symlink, 0o755, target.len() as u64);
        self.add(
            path,
            Upper::Symlink {
                target: target.to_vec(),
                attr,
            },
        )
    }

    /// Removes path and everything below it from the view; whiteouts a lower entry.
    fn drop_entry(&self, state: &mut State, path: &str) {
        let mut freed = 0;
        for key in keys_below(&state.upper, path) {
            freed += state.upper.remove(&key).map_or(0, |old| file_size(&old));
        }
        freed += state.upper.remove(path).map_or(0, |old| file_size(&old));
        state.release(freed);
        if self.lower_meta(&state.upper, path).is_some() {
            state.upper.insert(path.to_string(), Upper::Whiteout);
        }
        self.touch(state, parent(path));
        state.forget(path);
    }

    pub fn remove(&self, path: &str) -> Result<()> {
        let mut state = self.lock();
        if is_dir(&self.attr_of(&state.upper, path)?) {
            return Err(Error::IsDir);
        }
        self.drop_entry(&mut state, path);
        Ok(())
    }

    pub fn rmdir(&self, path: &str) -> Result<()> {
        if path.is_empty() {
            return Err(Error::Invalid);
        }
        let mut state = self.lock();
        // A client cannot see `._` files (the NFS server hides them), so they
        // must not keep a directory that looks empty.
        let children = self.children(&state.upper, path)?;
        if children.iter().any(|(name, _)| !name.starts_with("._")) {
            return Err(Error::NotEmpty);
        }
        self.drop_entry(&mut state, path);
        Ok(())
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        if from.is_empty() || to.is_empty() {
            return Err(Error::Invalid);
        }
        check_name(to.rsplit('/').next().unwrap_or(to))?;
        let mut state = self.lock();
        let mut source = self.attr_of(&state.upper, from)?;
        if !is_dir(&source) {
            // The copy frees the lock, so the checks below run after it.
            state = self.copy_up(state, from)?;
            source = self.attr_of(&state.upper, from)?;
        }
        self.require_dir(&state.upper, parent(to))?;
        if from == to {
            return Ok(());
        }
        if under(to, from) {
            return Err(Error::Invalid);
        }
        let source_is_dir = is_dir(&source);
        if let Ok(dest) = self.attr_of(&state.upper, to) {
            match (source_is_dir, is_dir(&dest)) {
                (true, true) if !self.children(&state.upper, to)?.is_empty() => {
                    return Err(Error::NotEmpty);
                }
                (true, false) => return Err(Error::NotDir),
                (false, true) => return Err(Error::IsDir),
                _ => {}
            }
        }
        // (old key, entry); the source itself sorts first.
        let mut moved: Vec<(String, Upper)> = if source_is_dir {
            // Moving lower content would need a deep copy-up; callers fall back to copying.
            let opaque = matches!(state.upper.get(from), Some(Upper::Dir { opaque: true, .. }));
            if !opaque && self.lower_meta(&state.upper, from).is_some() {
                return Err(Error::XDev);
            }
            let mut keys = keys_below(&state.upper, from);
            if state.upper.contains_key(from) {
                keys.insert(0, from.to_string());
            }
            let mut taken = Vec::new();
            for key in keys {
                let entry = state.upper.remove(&key).expect("listed");
                taken.push((key, entry));
            }
            taken
        } else {
            let entry = state.upper.remove(from).ok_or(Error::NotFound)?;
            vec![(from.to_string(), entry)]
        };
        let rest = moved.split_off(1);
        let (_, mut entry) = moved.pop().expect("source entry");
        if let Upper::Dir { opaque, .. } = &mut entry {
            *opaque = true; // nothing from lower may show through at the destination
        }
        if let Some(attr) = entry.attr_mut() {
            attr.ctime = Ts::now();
        }
        let freed = put(&mut state.upper, to, entry);
        state.release(freed);
        state.upper.extend(
            rest.into_iter()
                .map(|(key, sub)| (format!("{to}{}", &key[from.len()..]), sub)),
        );
        if self.lower_meta(&state.upper, from).is_some() {
            state.upper.insert(from.to_string(), Upper::Whiteout);
        }
        self.touch(&mut state, parent(from));
        self.touch(&mut state, parent(to));
        state.forget(to);
        state.move_ids(from, to);
        Ok(())
    }
}
