//! `NFSv3` adapter: serves an `Overlay` to the macOS NFS client over loopback.
#![expect(
    clippy::unused_async_trait_impl,
    clippy::trivially_copy_pass_by_ref,
    reason = "the nfs3_server traits are async, and its handlers pass handles by reference"
)]

use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use nfs3_server::nfs3_types::nfs3::{
    createverf3, fattr3, filename3, ftype3, nfspath3, nfsstat3, nfstime3, sattr3, set_atime,
    set_gid3, set_mode3, set_mtime, set_size3, set_uid3, specdata3, stable_how,
};
use nfs3_server::nfs3_types::rpc::auth_unix;
use nfs3_server::tcp::{Builder, NFSTcp};
use nfs3_server::vfs::{
    DirEntryPlus, FileHandleU64, NextResult, NfsFileSystem, NfsReadFileSystem, ReadDirPlusIterator,
};
use nix::unistd::Uid;
use tokio::runtime::Runtime;

use crate::overlay::{Attr, Error, Kind, Overlay, ROOT_ID, SetAttr, Ts, join};

type Handle = FileHandleU64;
type Reply<T> = Result<T, nfsstat3>;

const FSID: u64 = 0x7478;
const DEFAULT_FILE_MODE: u32 = 0o644;
const DEFAULT_DIR_MODE: u32 = 0o755;

pub(super) fn status(error: Error) -> nfsstat3 {
    match error {
        Error::NotFound => nfsstat3::NFS3ERR_NOENT,
        Error::Exists => nfsstat3::NFS3ERR_EXIST,
        Error::NotDir => nfsstat3::NFS3ERR_NOTDIR,
        Error::IsDir => nfsstat3::NFS3ERR_ISDIR,
        Error::NotEmpty => nfsstat3::NFS3ERR_NOTEMPTY,
        Error::Invalid => nfsstat3::NFS3ERR_INVAL,
        Error::XDev => nfsstat3::NFS3ERR_XDEV,
        Error::NotSupported => nfsstat3::NFS3ERR_NOTSUPP,
        Error::Io => nfsstat3::NFS3ERR_IO,
        Error::TooBig => nfsstat3::NFS3ERR_FBIG,
        Error::NoSpace => nfsstat3::NFS3ERR_NOSPC,
    }
}

fn time(stamp: Ts) -> nfstime3 {
    nfstime3 {
        seconds: u32::try_from(stamp.sec.max(0)).unwrap_or(u32::MAX),
        nseconds: u32::try_from(stamp.nsec.max(0)).unwrap_or(0),
    }
}

fn stamp(time: nfstime3) -> Ts {
    Ts {
        sec: i64::from(time.seconds),
        nsec: i64::from(time.nseconds),
    }
}

/// Attributes as the client sees them. The id is the file id.
pub(super) fn fattr(attr: &Attr) -> fattr3 {
    let type_ = match attr.kind {
        Kind::File => ftype3::NF3REG,
        Kind::Dir => ftype3::NF3DIR,
        Kind::Symlink => ftype3::NF3LNK,
        // The client refuses to open a fifo, so a lower fifo cannot hang the server.
        Kind::Other => ftype3::NF3FIFO,
    };
    fattr3 {
        type_,
        mode: attr.mode,
        nlink: attr.nlink,
        uid: attr.uid,
        gid: attr.gid,
        size: attr.size,
        used: attr.size,
        rdev: specdata3::default(),
        fsid: FSID,
        fileid: attr.id,
        atime: time(attr.atime),
        mtime: time(attr.mtime),
        ctime: time(attr.ctime),
    }
}

pub(super) fn setattr(set: &sattr3) -> SetAttr {
    let mut mapped = SetAttr::default();
    if let set_mode3::Some(mode) = set.mode {
        mapped.mode = Some(mode);
    }
    if let set_uid3::Some(uid) = set.uid {
        mapped.uid = Some(uid);
    }
    if let set_gid3::Some(gid) = set.gid {
        mapped.gid = Some(gid);
    }
    if let set_size3::Some(size) = set.size {
        mapped.size = Some(size);
    }
    mapped.atime = match set.atime {
        set_atime::DONT_CHANGE => None,
        set_atime::SET_TO_SERVER_TIME => Some(Ts::now()),
        set_atime::SET_TO_CLIENT_TIME(client) => Some(stamp(client)),
    };
    mapped.mtime = match set.mtime {
        set_mtime::DONT_CHANGE => None,
        set_mtime::SET_TO_SERVER_TIME => Some(Ts::now()),
        set_mtime::SET_TO_CLIENT_TIME(client) => Some(stamp(client)),
    };
    mapped
}

/// macOS stores extended attributes of an NFS file in a `._name` file. Hiding
/// them keeps the repository free of copies that no one asked for.
pub(super) fn is_apple_double(name: &str) -> bool {
    name.starts_with("._")
}

/// The cookie of a listing entry: a hash of its name, never 0, which means
/// "from the start". A listing is sorted by cookie, so the next page starts
/// after the last name sent, even when names before it are gone. Two names
/// with one hash at a page edge would lose the second; 64 bits make that rare.
fn cookie(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish().max(1)
}

/// The names of a listing in cookie order, from the first one after `after`.
fn page(names: Vec<String>, after: u64) -> Vec<(u64, String)> {
    let mut keyed = Vec::new();
    for name in names {
        if !is_apple_double(&name) {
            keyed.push((cookie(&name), name));
        }
    }
    keyed.sort_unstable();
    let start = keyed.partition_point(|(key, _)| *key <= after);
    keyed.split_off(start)
}

fn has_more(set: &SetAttr) -> bool {
    set.uid.is_some()
        || set.gid.is_some()
        || set.size.is_some()
        || set.atime.is_some()
        || set.mtime.is_some()
}

fn utf8<'a>(name: &'a filename3<'_>) -> Reply<&'a str> {
    std::str::from_utf8(name.as_ref()).map_err(|_| nfsstat3::NFS3ERR_INVAL)
}

/// A name that one directory entry can have.
fn plain<'a>(name: &'a filename3<'_>) -> Reply<&'a str> {
    let text = utf8(name)?;
    if text.is_empty() || text == "." || text == ".." || text.contains('/') {
        return Err(nfsstat3::NFS3ERR_INVAL);
    }
    Ok(text)
}

pub(super) struct Nfs {
    overlay: Arc<Overlay>,
}

impl Nfs {
    fn path(&self, id: &Handle) -> Reply<String> {
        self.overlay.path(id.as_u64()).map_err(status)
    }

    /// Path of an entry that exists, or can exist. Hidden names are absent.
    fn existing(&self, dir: &Handle, name: &filename3<'_>) -> Reply<String> {
        let text = plain(name)?;
        if is_apple_double(text) {
            return Err(nfsstat3::NFS3ERR_NOENT);
        }
        Ok(join(&self.path(dir)?, text))
    }

    /// Path of an entry to create. Hidden names cannot be created.
    fn fresh(&self, dir: &Handle, name: &filename3<'_>) -> Reply<String> {
        if is_apple_double(plain(name)?) {
            return Err(nfsstat3::NFS3ERR_NOTSUPP);
        }
        self.existing(dir, name)
    }

    /// Applies the attributes a create or mkdir carried beyond its mode.
    fn settle(&self, path: &str, attr: &Attr, set: &SetAttr) -> Reply<fattr3> {
        if !has_more(set) {
            return Ok(fattr(attr));
        }
        let rest = SetAttr { mode: None, ..*set };
        self.overlay
            .setattr(path, &rest)
            .map(|done| fattr(&done))
            .map_err(status)
    }
}

/// The entries of one directory listing. The attributes of an entry are read
/// when the server asks for it, so a page costs one page of reads.
struct Entries {
    overlay: Arc<Overlay>,
    dir: String,
    names: Vec<(u64, String)>,
    index: usize,
}

impl ReadDirPlusIterator<Handle> for Entries {
    async fn next(&mut self) -> NextResult<DirEntryPlus<Handle>> {
        while let Some((cookie, name)) = self.names.get(self.index) {
            self.index += 1;
            // A name that is hidden or removed has no attributes: skip it.
            let Ok(attr) = self.overlay.getattr(&join(&self.dir, name)) else {
                continue;
            };
            return NextResult::Ok(DirEntryPlus {
                fileid: attr.id,
                name: name.clone().into_bytes().into(),
                cookie: *cookie,
                name_handle: Some(attr.id.into()),
                name_attributes: Some(fattr(&attr)),
            });
        }
        NextResult::Eof
    }
}

impl NfsReadFileSystem for Nfs {
    type Handle = Handle;

    fn root_dir(&self) -> Handle {
        ROOT_ID.into()
    }

    /// Only calls that claim the uid of the user who runs `tx` (or root) may
    /// use the view. The client chooses that uid, so a crafted client of
    /// another local user passes. See the limits in docs/run.md.
    // shortcut: no proof of the caller, require the privileged source port of the kernel client when nfs3_server exposes the peer.
    fn authorize(&self, auth: Option<&auth_unix>) -> bool {
        auth.is_some_and(|auth| auth.uid == Uid::current().as_raw() || auth.uid == 0)
    }

    async fn lookup(&self, dirid: &Handle, filename: &filename3<'_>) -> Reply<Handle> {
        let text = utf8(filename)?;
        if is_apple_double(text) {
            return Err(nfsstat3::NFS3ERR_NOENT);
        }
        let path = self
            .overlay
            .lookup(&self.path(dirid)?, text)
            .map_err(status)?;
        Ok(self.overlay.id(&path).into())
    }

    async fn getattr(&self, id: &Handle) -> Reply<fattr3> {
        let attr = self.overlay.getattr(&self.path(id)?).map_err(status)?;
        Ok(fattr(&attr))
    }

    async fn read(&self, id: &Handle, offset: u64, count: u32) -> Reply<(Bytes, bool)> {
        let count = usize::try_from(count).map_err(|_| nfsstat3::NFS3ERR_INVAL)?;
        let (data, eof) = self
            .overlay
            .read(&self.path(id)?, offset, count)
            .map_err(status)?;
        Ok((Bytes::from(data), eof))
    }

    async fn readdirplus(
        &self,
        dirid: &Handle,
        cookie: u64,
    ) -> Reply<impl ReadDirPlusIterator<Handle>> {
        let dir = self.path(dirid)?;
        let names = page(self.overlay.names(&dir).map_err(status)?, cookie);
        Ok(Entries {
            overlay: Arc::clone(&self.overlay),
            dir,
            names,
            index: 0,
        })
    }

    async fn readlink(&self, id: &Handle) -> Reply<nfspath3<'_>> {
        let target = self.overlay.readlink(&self.path(id)?).map_err(status)?;
        Ok(nfspath3::from(target))
    }
}

impl NfsFileSystem for Nfs {
    async fn setattr(&self, id: &Handle, set: sattr3) -> Reply<fattr3> {
        let attr = self
            .overlay
            .setattr(&self.path(id)?, &setattr(&set))
            .map_err(status)?;
        Ok(fattr(&attr))
    }

    async fn write(
        &self,
        id: &Handle,
        offset: u64,
        data: Bytes,
        _stable: stable_how,
    ) -> Reply<(fattr3, stable_how)> {
        let attr = self
            .overlay
            .write(&self.path(id)?, offset, &data)
            .map_err(status)?;
        // RAM only: every write is as stable as it gets.
        Ok((fattr(&attr), stable_how::FILE_SYNC))
    }

    async fn create(
        &self,
        dirid: &Handle,
        filename: &filename3<'_>,
        attr: sattr3,
    ) -> Reply<(Handle, fattr3)> {
        let path = self.fresh(dirid, filename)?;
        let set = setattr(&attr);
        // UNCHECKED create: an existing file gets the attributes (a truncate, usually).
        let existing = self.overlay.getattr(&path);
        let mapped = if existing.is_ok_and(|found| found.kind == Kind::File) {
            let done = self.overlay.setattr(&path, &set).map_err(status)?;
            fattr(&done)
        } else {
            let made = self
                .overlay
                .create(&path, set.mode.unwrap_or(DEFAULT_FILE_MODE))
                .map_err(status)?;
            self.settle(&path, &made, &set)?
        };
        Ok((mapped.fileid.into(), mapped))
    }

    // shortcut: the verifier is ignored, so a retransmitted exclusive create gets EXIST; store it if that shows up.
    async fn create_exclusive(
        &self,
        dirid: &Handle,
        filename: &filename3<'_>,
        _createverf: createverf3,
    ) -> Reply<Handle> {
        let path = self.fresh(dirid, filename)?;
        let made = self
            .overlay
            .create(&path, DEFAULT_FILE_MODE)
            .map_err(status)?;
        Ok(made.id.into())
    }

    async fn mkdir(
        &self,
        dirid: &Handle,
        dirname: &filename3<'_>,
        attr: sattr3,
    ) -> Reply<(Handle, fattr3)> {
        let path = self.fresh(dirid, dirname)?;
        let set = setattr(&attr);
        let made = self
            .overlay
            .mkdir(&path, set.mode.unwrap_or(DEFAULT_DIR_MODE))
            .map_err(status)?;
        let mapped = self.settle(&path, &made, &set)?;
        Ok((mapped.fileid.into(), mapped))
    }

    // The server routes both REMOVE and RMDIR here.
    async fn remove(&self, dirid: &Handle, filename: &filename3<'_>) -> Reply<()> {
        let path = self.existing(dirid, filename)?;
        let found = self.overlay.getattr(&path).map_err(status)?;
        let done = if found.kind == Kind::Dir {
            self.overlay.rmdir(&path)
        } else {
            self.overlay.remove(&path)
        };
        done.map_err(status)
    }

    async fn rename<'name>(
        &self,
        from_dirid: &Handle,
        from_filename: &filename3<'name>,
        to_dirid: &Handle,
        to_filename: &filename3<'name>,
    ) -> Reply<()> {
        let from = self.existing(from_dirid, from_filename)?;
        let to = self.fresh(to_dirid, to_filename)?;
        self.overlay.rename(&from, &to).map_err(status)
    }

    async fn symlink<'name>(
        &self,
        dirid: &Handle,
        linkname: &filename3<'name>,
        symlink: &nfspath3<'name>,
        _attr: &sattr3,
    ) -> Reply<(Handle, fattr3)> {
        let path = self.fresh(dirid, linkname)?;
        let made = self
            .overlay
            .symlink(&path, symlink.as_ref())
            .map_err(status)?;
        let mapped = fattr(&made);
        Ok((mapped.fileid.into(), mapped))
    }

    async fn commit(&self, _id: &Handle, _offset: u64, _count: u32) -> Reply<()> {
        Ok(())
    }
}

/// An NFS server on 127.0.0.1 in a runtime that this struct owns.
pub(super) struct Server {
    runtime: Option<Runtime>,
    port: u16,
}

impl Server {
    pub(super) fn start(overlay: Arc<Overlay>) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| format!("cannot start the NFS runtime: {error}"))?;
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let listener = runtime
            .block_on(Builder::new().filesystem(Nfs { overlay }).bind(address))
            .map_err(|error| format!("cannot bind the NFS server: {error}"))?;
        let port = listener.get_listen_port();
        runtime.spawn(async move {
            let _ = listener.handle_forever().await;
        });
        Ok(Self {
            runtime: Some(runtime),
            port,
        })
    }

    pub(super) fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Attr {
        Attr {
            id: 42,
            kind: Kind::File,
            mode: 0o4755,
            nlink: 3,
            uid: 501,
            gid: 20,
            size: 1234,
            atime: Ts { sec: 7, nsec: 8 },
            mtime: Ts {
                sec: 1_700_000_000,
                nsec: 123_456_789,
            },
            ctime: Ts { sec: 9, nsec: 10 },
        }
    }

    #[test]
    fn attributes_keep_mode_owner_size_id_and_nanosecond_times() {
        let mapped = fattr(&sample());
        assert!(matches!(mapped.type_, ftype3::NF3REG));
        assert_eq!(mapped.mode, 0o4755);
        assert_eq!((mapped.nlink, mapped.uid, mapped.gid), (3, 501, 20));
        assert_eq!((mapped.size, mapped.fileid), (1234, 42));
        assert_eq!((mapped.atime.seconds, mapped.atime.nseconds), (7, 8));
        assert_eq!(
            (mapped.mtime.seconds, mapped.mtime.nseconds),
            (1_700_000_000, 123_456_789)
        );
        assert_eq!((mapped.ctime.seconds, mapped.ctime.nseconds), (9, 10));
    }

    #[test]
    fn kinds_map_to_nfs_types() {
        let kind = |kind| fattr(&Attr { kind, ..sample() }).type_;
        assert!(matches!(kind(Kind::Dir), ftype3::NF3DIR));
        assert!(matches!(kind(Kind::Symlink), ftype3::NF3LNK));
        assert!(matches!(kind(Kind::Other), ftype3::NF3FIFO));
    }

    #[test]
    fn times_outside_the_wire_range_are_clamped() {
        let early = Attr {
            mtime: Ts { sec: -5, nsec: 0 },
            ..sample()
        };
        let late = Attr {
            mtime: Ts {
                sec: i64::from(u32::MAX) + 10,
                nsec: 0,
            },
            ..sample()
        };
        assert_eq!(fattr(&early).mtime.seconds, 0);
        assert_eq!(fattr(&late).mtime.seconds, u32::MAX);
    }

    #[test]
    fn errors_map_to_nfs_status() {
        let table = [
            (Error::NotFound, nfsstat3::NFS3ERR_NOENT),
            (Error::Exists, nfsstat3::NFS3ERR_EXIST),
            (Error::NotDir, nfsstat3::NFS3ERR_NOTDIR),
            (Error::IsDir, nfsstat3::NFS3ERR_ISDIR),
            (Error::NotEmpty, nfsstat3::NFS3ERR_NOTEMPTY),
            (Error::Invalid, nfsstat3::NFS3ERR_INVAL),
            (Error::XDev, nfsstat3::NFS3ERR_XDEV),
            (Error::NotSupported, nfsstat3::NFS3ERR_NOTSUPP),
            (Error::Io, nfsstat3::NFS3ERR_IO),
            (Error::TooBig, nfsstat3::NFS3ERR_FBIG),
            (Error::NoSpace, nfsstat3::NFS3ERR_NOSPC),
        ];
        for (error, expected) in table {
            assert_eq!(status(error), expected, "{error:?}");
        }
    }

    #[test]
    fn set_fields_map_and_untouched_fields_stay_none() {
        let set = sattr3 {
            mode: set_mode3::Some(0o600),
            size: set_size3::Some(0),
            mtime: set_mtime::SET_TO_CLIENT_TIME(nfstime3 {
                seconds: 11,
                nseconds: 12,
            }),
            ..sattr3::default()
        };
        let mapped = setattr(&set);
        assert_eq!((mapped.mode, mapped.size), (Some(0o600), Some(0)));
        assert_eq!(mapped.mtime, Some(Ts { sec: 11, nsec: 12 }));
        assert!(mapped.uid.is_none() && mapped.gid.is_none() && mapped.atime.is_none());
    }

    #[test]
    fn a_server_time_request_gets_the_current_time() {
        let set = sattr3 {
            atime: set_atime::SET_TO_SERVER_TIME,
            ..sattr3::default()
        };
        assert!(
            setattr(&set)
                .atime
                .is_some_and(|stamp| stamp.sec > 1_700_000_000)
        );
    }

    #[test]
    fn only_apple_double_names_are_hidden() {
        assert!(is_apple_double("._main.rs"));
        assert!(!is_apple_double(".gitignore"));
        assert!(!is_apple_double("a._b"));
    }

    #[test]
    fn the_next_page_starts_after_the_last_name_sent_when_names_before_it_are_gone() {
        let names: Vec<String> = (0..100).map(|number| format!("f{number}")).collect();
        let first = page(names, 0);
        assert_eq!(first.len(), 100);
        let (sent, rest) = first.split_at(40);
        let after = sent.last().expect("a first page").0;
        // The client removed every name that it was sent, as a delete loop does.
        let left: Vec<String> = rest.iter().map(|(_, name)| name.clone()).collect();
        let next: Vec<String> = page(left.clone(), after)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(next, left);
        let none: Vec<(u64, String)> = Vec::new();
        assert_eq!(page(vec!["._a".into()], 0), none);
    }
}
