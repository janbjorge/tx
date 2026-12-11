use crate::root::STATE_DIR;
use anyhow::{Context, Result, anyhow};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tokio::net::{UnixListener, UnixStream};
use tx_domain::buffer::sha256_hex;

pub(crate) fn current_uid() -> Option<u32> {
    static CACHED_UID: OnceLock<Option<u32>> = OnceLock::new();
    *CACHED_UID.get_or_init(|| {
        // Avoid unsafe libc::getuid by reading kernel-assigned ownership on a private probe file.
        let probe = std::env::temp_dir().join(format!("tx-uid-probe-{}", std::process::id()));
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&probe)
            .ok()?;
        let uid = file.metadata().ok().map(|meta| meta.uid());
        let _ = fs::remove_file(&probe);
        uid
    })
}

pub(crate) fn socket_base_dir(home: Option<&str>, xdg_runtime_dir: Option<&str>) -> PathBuf {
    if let Some(home_dir) = home
        && !home_dir.is_empty()
    {
        return PathBuf::from(home_dir).join(".cache").join("tx");
    }
    if let Some(runtime_dir) = xdg_runtime_dir
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("tx");
    }
    if let Some(uid) = current_uid() {
        return std::env::temp_dir().join(format!("tx-{uid}"));
    }
    std::env::temp_dir().join("tx")
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(anyhow!(
                    "refusing to use symlink as socket directory {}",
                    dir.display()
                ));
            }
            if !meta.is_dir() {
                return Err(anyhow!(
                    "socket directory path is not a directory {}",
                    dir.display()
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("failed to create socket directory {}", dir.display()))?;
        }
        Err(err) => {
            return Err(err)
                .with_context(|| format!("failed to inspect socket directory {}", dir.display()));
        }
    }

    let meta = fs::symlink_metadata(dir)
        .with_context(|| format!("failed to inspect socket directory {}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(anyhow!(
            "refusing to use non-directory socket path {}",
            dir.display()
        ));
    }
    if let Some(uid) = current_uid()
        && meta.uid() != uid
    {
        return Err(anyhow!(
            "socket directory {} is not owned by current user",
            dir.display()
        ));
    }
    // Setting 0o700 also fails with EPERM if another non-root user owns the directory.
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("failed to secure socket directory {}", dir.display()))
}

fn tighten_socket_permissions(sock_path: &Path) -> Result<()> {
    fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("failed to secure socket {}", sock_path.display()))
}

fn cache_base_dir() -> PathBuf {
    let home = std::env::var("HOME").ok();
    let xdg_runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok();
    socket_base_dir(home.as_deref(), xdg_runtime_dir.as_deref())
}

fn cache_name(root: &Path) -> Result<String> {
    let canonical = fs::canonicalize(root)
        .with_context(|| format!("cannot canonicalize workspace root {}", root.display()))?;
    let hash = sha256_hex(canonical.to_string_lossy().as_bytes());
    Ok(hash[..16].to_string())
}

pub fn socket_path_for_root(root: &Path) -> Result<PathBuf> {
    let name = cache_name(root)?;
    let base_dir = cache_base_dir();
    ensure_private_dir(&base_dir)?;
    Ok(base_dir.join(format!("{name}.sock")))
}

/// Where tx kept the state database of `root` before `.tx/` existed.
pub(crate) fn legacy_db_path(root: &Path) -> Result<PathBuf> {
    Ok(cache_base_dir().join(format!("{}.db", cache_name(root)?)))
}

/// The state database of the workspace at `root`.
pub fn db_path_for_root(root: &Path) -> Result<PathBuf> {
    let canonical = fs::canonicalize(root)
        .with_context(|| format!("cannot canonicalize workspace root {}", root.display()))?;
    Ok(canonical.join(STATE_DIR).join("state.db"))
}

/// The nearest ancestor of `dir` (itself included) that has a daemon
/// socket, else `dir`. Lets a client started in a subdirectory find the
/// workspace daemon instead of spawning a new one for the subdirectory.
pub fn root_with_daemon(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|ancestor| socket_path_for_root(ancestor).is_ok_and(|sock| sock.exists()))
        .unwrap_or(dir)
        .to_path_buf()
}

pub(crate) struct BoundListener {
    pub(crate) listener: UnixListener,
    _lock: fs::File,
}

fn lock_path_for_socket(sock_path: &Path) -> PathBuf {
    let mut path = sock_path.to_path_buf();
    path.set_extension("lock");
    path
}

pub(crate) async fn bind_daemon_listener(sock_path: &Path) -> Result<Option<BoundListener>> {
    let lock_path = lock_path_for_socket(sock_path);
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .with_context(|| format!("failed to open daemon lock {}", lock_path.display()))?;
    match lock_file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        Err(fs::TryLockError::Error(err)) => {
            return Err(err)
                .with_context(|| format!("failed to lock daemon lock {}", lock_path.display()));
        }
    }

    match UnixListener::bind(sock_path) {
        Ok(listener) => {
            tighten_socket_permissions(sock_path)?;
            Ok(Some(BoundListener {
                listener,
                _lock: lock_file,
            }))
        }
        Err(err) if err.kind() == ErrorKind::AddrInUse => {
            if UnixStream::connect(sock_path).await.is_ok() {
                return Ok(None);
            }
            let _ = fs::remove_file(sock_path);
            match UnixListener::bind(sock_path) {
                Ok(listener) => {
                    tighten_socket_permissions(sock_path)?;
                    Ok(Some(BoundListener {
                        listener,
                        _lock: lock_file,
                    }))
                }
                Err(retry_err) if retry_err.kind() == ErrorKind::AddrInUse => Ok(None),
                Err(retry_err) => Err(retry_err)
                    .with_context(|| format!("failed to bind {}", sock_path.display())),
            }
        }
        Err(err) => Err(err).with_context(|| format!("failed to bind {}", sock_path.display())),
    }
}
