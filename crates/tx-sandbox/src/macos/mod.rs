//! macOS backend: an NFS server inside `tx` shows the overlay, and `mount_nfs`
//! mounts it at a stable path below the repository (ADR-0014).

mod mount;
mod nfs;

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tx_app::Sandbox;
use tx_domain::view::ViewSpec;

use crate::overlay::Overlay;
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

/// The agent name becomes a path part, so it must stay one.
fn check_agent(agent: &str) -> Result<(), String> {
    let plain = !agent.is_empty() && agent != "." && agent != ".." && !agent.contains(['/', '\0']);
    if plain {
        Ok(())
    } else {
        Err(format!("agent name {agent:?} is not usable in a path"))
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

/// ADR-0014 D4: the build cache is on disk, per agent, unless the caller chose one.
fn target_env(env: &[(String, String)], cache: &Path, inherited: bool) -> Vec<(String, String)> {
    let mut full = env.to_vec();
    let chosen = inherited || env.iter().any(|(key, _)| key == "CARGO_TARGET_DIR");
    if !chosen {
        full.push(("CARGO_TARGET_DIR".into(), cache.display().to_string()));
    }
    full
}

/// ADR-0014 D5: one run for each agent. The kernel drops the lock when the
/// process dies, so a crash cannot leave a stuck lock.
fn acquire(path: &Path, agent: &str) -> Result<File, String> {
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

/// Unmounts the views of runs that died. A view is stale when its agent lock is free.
fn sweep(run_dir: &Path) {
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
        let run_dir = root.join(".tx").join("run");
        let view = run_dir.join(&self.agent).join("view");
        let cache = root
            .join(".tx")
            .join("cache")
            .join(&self.agent)
            .join("target");
        let view_cwd = view_cwd(&root, &view, &cwd)?;
        fs::create_dir_all(&view)
            .map_err(|error| format!("cannot create {}: {error}", view.display()))?;
        let _lock = acquire(&run_dir.join(format!("{}.lock", self.agent)), &self.agent)?;
        sweep(&run_dir);
        let overlay =
            Overlay::new(&root, spec).map_err(|error| format!("cannot build the view: {error}"))?;
        let session = Session::start(Arc::new(overlay), &view)?;
        let inherited = std::env::var_os("CARGO_TARGET_DIR").is_some();
        let code = supervisor::run(cmd, &view_cwd, &target_env(env, &cache, inherited));
        drop(session);
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tx-macos-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_agent_name_must_stay_one_path_part() {
        assert!(check_agent("w4").is_ok());
        assert!(check_agent("agent-1.x").is_ok());
        for bad in ["", ".", "..", "a/b", "../x", "a\0b"] {
            assert!(check_agent(bad).is_err(), "{bad:?}");
        }
    }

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

    #[test]
    fn the_cache_dir_is_the_default_unless_the_caller_chose_one() {
        let cache = Path::new("/repo/.tx/cache/w4/target");
        let want = (
            "CARGO_TARGET_DIR".to_string(),
            "/repo/.tx/cache/w4/target".to_string(),
        );
        assert_eq!(target_env(&[], cache, false), std::slice::from_ref(&want));
        let own = ("CARGO_TARGET_DIR".to_string(), "/mine".to_string());
        assert_eq!(target_env(std::slice::from_ref(&own), cache, false), [own]);
        assert_eq!(target_env(&[], cache, true), Vec::<(String, String)>::new());
        let other = ("A".to_string(), "b".to_string());
        assert_eq!(
            target_env(std::slice::from_ref(&other), cache, false),
            [other, want]
        );
    }

    #[test]
    fn a_second_lock_of_the_same_agent_is_refused_at_once() {
        let dir = scratch("lock");
        let path = dir.join("w4.lock");
        let first = acquire(&path, "w4").unwrap();
        let error = acquire(&path, "w4").unwrap_err();
        assert!(error.contains("already has a run in progress"), "{error}");
        drop(first);
        assert!(acquire(&path, "w4").is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn locks_of_different_agents_do_not_clash() {
        let dir = scratch("locks");
        let _first = acquire(&dir.join("a.lock"), "a").unwrap();
        assert!(acquire(&dir.join("b.lock"), "b").is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
}
