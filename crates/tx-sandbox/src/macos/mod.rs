//! macOS backend: an NFS server inside `tx` shows the overlay, and `mount_nfs`
//! mounts it at a stable path below the repository (ADR-0014).

mod fence;
mod mount;
mod nfs;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tx_app::Sandbox;
use tx_domain::view::ViewSpec;

use crate::overlay::Overlay;
use crate::run_common::{
    acquire_lock, check_agent, chosen_target, refuse_symlinks, target_env, view_stamps,
};
use crate::supervisor;

/// Runs commands on a view of one agent. The view is an NFS mount at
/// `<root>/.tx/run/<agent>/view`.
pub struct MacosSandbox {
    root: PathBuf,
    agent: String,
    cwd: PathBuf,
}

impl MacosSandbox {
    /// `cwd` is where the command starts. It must be inside `root`.
    pub fn new(
        root: impl Into<PathBuf>,
        agent: impl Into<String>,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            root: root.into(),
            agent: agent.into(),
            cwd: cwd.into(),
        }
    }
}

/// Where `cwd` is inside the view. `root` and `cwd` are canonical.
fn view_cwd(root: &Path, view: &Path, cwd: &Path) -> Result<PathBuf, String> {
    let inside = cwd.strip_prefix(root).map_err(|_| {
        format!(
            "{} is outside the repository {}",
            cwd.display(),
            root.display()
        )
    })?;
    Ok(view.join(inside))
}

/// Unmounts the views of runs that died. A view is stale when its agent lock is free.
/// The caller holds the lock of agent `own`, so a view of `own` is stale too.
fn sweep(run_dir: &Path, own: &str) {
    for dir in mount::mounted() {
        let Ok(rest) = dir.strip_prefix(run_dir) else {
            continue;
        };
        let parts: Vec<_> = rest.components().collect();
        let [agent, view] = parts.as_slice() else {
            continue;
        };
        if view.as_os_str() != "view" {
            continue;
        }
        if agent.as_os_str() == own {
            mount::unmount(&dir);
            continue;
        }
        let lock = run_dir.join(format!("{}.lock", agent.as_os_str().to_string_lossy()));
        // Held while we unmount, so no run of that agent starts in between.
        let held = match File::open(&lock) {
            Ok(file) => file.try_lock().map(|()| file).ok(),
            Err(_) => None,
        };
        if held.is_some() || !lock.exists() {
            mount::unmount(&dir);
        }
    }
}

/// A mounted view. Dropping it unmounts, then stops the server.
struct Session {
    view: PathBuf,
    // Dropped after the unmount, so the client never meets a dead server.
    server: nfs::Server,
}

impl Session {
    fn start(overlay: Arc<Overlay>, view: &Path) -> Result<Self, String> {
        let server = nfs::Server::start(overlay)?;
        let session = Self {
            view: view.to_path_buf(),
            server,
        };
        mount::mount(session.server.port(), view)?;
        Ok(session)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !mount::unmount(&self.view) {
            eprintln!("tx: could not unmount {}", self.view.display());
        }
    }
}

impl Sandbox for MacosSandbox {
    fn run(
        &self,
        spec: &ViewSpec,
        cmd: &[String],
        env: &[(String, String)],
    ) -> Result<i32, String> {
        check_agent(&self.agent)?;
        let root = fs::canonicalize(&self.root)
            .map_err(|error| format!("cannot open {}: {error}", self.root.display()))?;
        let cwd = fs::canonicalize(&self.cwd)
            .map_err(|error| format!("cannot open {}: {error}", self.cwd.display()))?;
        refuse_symlinks(&root, &self.agent)?;
        let run_dir = root.join(".tx").join("run");
        let view = run_dir.join(&self.agent).join("view");
        let cache = root
            .join(".tx")
            .join("cache")
            .join(&self.agent)
            .join("target");
        let view_cwd = view_cwd(&root, &view, &cwd)?;
        fs::create_dir_all(&run_dir)
            .map_err(|error| format!("cannot create {}: {error}", run_dir.display()))?;
        let _lock = acquire_lock(&run_dir.join(format!("{}.lock", self.agent)), &self.agent)?;
        sweep(&run_dir, &self.agent);
        // After the sweep, because the dir cannot be read below a dead mount.
        fs::create_dir_all(&view)
            .map_err(|error| format!("cannot create {}: {error}", view.display()))?;
        let overlay =
            Overlay::new(&root, spec).map_err(|error| format!("cannot build the view: {error}"))?;
        let record = cache.with_file_name("view-mtimes");
        overlay.stamp(&view_stamps(&root, &record, spec)?)?;
        let session = Session::start(Arc::new(overlay), &view)?;
        let inherited = std::env::var_os("CARGO_TARGET_DIR");
        let target = chosen_target(env, inherited.clone())
            .map_or_else(|| cache.clone(), |dir| view_cwd.join(dir));
        let fenced = fence::command(&root, [&view, &target], spec, cmd);
        let mut env = target_env(env, &cache, inherited);
        // The inherited PWD names the repository, so a command would read and write
        // the disk through it.
        env.push(("PWD".into(), view_cwd.display().to_string()));
        // Cargo makes a missing dir through a new dir beside it, which the fence
        // refuses. A dir that cannot be made is an error of the command.
        let _ = fs::create_dir_all(&target);
        let code = supervisor::run(&fenced, &view_cwd, &env);
        drop(session);
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cwd_maps_into_the_view() {
        let root = Path::new("/repo");
        let view = Path::new("/repo/.tx/run/w4/view");
        assert_eq!(view_cwd(root, view, root).unwrap(), view);
        assert_eq!(
            view_cwd(root, view, Path::new("/repo/crates/a")).unwrap(),
            view.join("crates/a")
        );
        let error = view_cwd(root, view, Path::new("/elsewhere")).unwrap_err();
        assert!(error.contains("outside the repository"), "{error}");
    }
}
