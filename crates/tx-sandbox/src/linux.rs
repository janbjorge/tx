//! Linux backend: bubblewrap overlay (ADR-0014, D4 to D8).
//!
//! The view is a tmpfs overlay at the repository path inside bubblewrap. The
//! lower layers are the repository and a stage dir that holds the staged
//! files. The kernel frees the overlay when the last process in the sandbox
//! ends.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use tx_app::Sandbox;
use tx_domain::view::ViewSpec;

use crate::supervisor;

/// Oldest bubblewrap with --overlay-src and --tmp-overlay (D6).
const MIN_VERSION: (u32, u32) = (0, 11);

/// Set to 1 to drop --proc. A container cannot mount a fresh /proc together
/// with --unshare-pid; a real host can.
const NO_PROC_VAR: &str = "TX_RUN_NO_PROC";

pub struct LinuxSandbox {
    root: PathBuf,
    agent: String,
    cwd: PathBuf,
}

impl LinuxSandbox {
    #[must_use]
    pub fn new(root: PathBuf, agent: String, cwd: PathBuf) -> Self {
        Self { root, agent, cwd }
    }
}

/// Removes the per-agent stage dir on every path out of a run.
struct StageGuard(PathBuf);

impl Drop for StageGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The stage dir is outside the repository: the kernel refuses an overlay
/// whose lower layers overlap, and a stage under the root would overlap it.
#[must_use]
pub fn stage_dir(root: &Path, agent: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    std::env::temp_dir().join(format!("tx-run-{agent}-{:016x}", hasher.finish()))
}

impl Sandbox for LinuxSandbox {
    fn run(
        &self,
        spec: &ViewSpec,
        cmd: &[String],
        env: &[(String, String)],
    ) -> Result<i32, String> {
        let agent = self.agent.as_str();
        if agent.is_empty() || agent == ".." || agent.contains(['/', '\\']) {
            return Err(format!("agent name {agent:?} cannot be used in a path"));
        }
        let version = Command::new("bwrap")
            .arg("--version")
            .output()
            .map_err(|error| {
                format!("cannot run bwrap (bubblewrap 0.11 or later is needed): {error}")
            })?;
        check_bwrap_version(&String::from_utf8_lossy(&version.stdout))?;

        let run_dir = self.root.join(".tx/run");
        fs::create_dir_all(&run_dir)
            .map_err(|error| format!("cannot create {}: {error}", run_dir.display()))?;
        let _lock = acquire_lock(&run_dir.join(format!("{agent}.lock")))?;
        // The lock is ours, so a stage dir that is left over belongs to a dead run.
        let stage = stage_dir(&self.root, agent);
        let _ = fs::remove_dir_all(&stage);
        let _guard = StageGuard(stage.clone());
        write_stage(&stage, spec.files())?;
        let cache = self.root.join(".tx/cache").join(agent).join("target");
        fs::create_dir_all(&cache)
            .map_err(|error| format!("cannot create {}: {error}", cache.display()))?;

        let with_proc = std::env::var_os(NO_PROC_VAR).is_none_or(|value| value != "1");
        let mut command = vec!["bwrap".to_string()];
        command.extend(bwrap_argv(
            &self.root,
            &stage,
            &cache,
            &self.cwd,
            cmd,
            with_proc,
            cargo_home().as_deref(),
        ));
        let env = with_cache_env(
            env,
            &cache,
            std::env::var("CARGO_TARGET_DIR").ok().as_deref(),
        );
        Ok(supervisor::run(&command, &self.root, &env))
    }
}

/// The cargo home that the view binds writable: CARGO_HOME, else $HOME/.cargo.
/// None when the directory does not exist.
fn cargo_home() -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))?;
    home.is_dir().then_some(home)
}

/// The bubblewrap arguments for one run. The later --overlay-src is on top of
/// the earlier one, so staged files shadow the repository.
#[must_use]
pub fn bwrap_argv(
    root: &Path,
    stage: &Path,
    cache: &Path,
    cwd: &Path,
    cmd: &[String],
    with_proc: bool,
    cargo_home: Option<&Path>,
) -> Vec<String> {
    let mut argv = vec![
        "--die-with-parent",
        "--unshare-pid",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    if with_proc {
        argv.extend(["--proc".to_string(), "/proc".to_string()]);
    }
    // rustc and cc write temp files under /tmp, which --ro-bind / / leaves read-only.
    argv.extend(["--tmpfs".to_string(), "/tmp".to_string()]);
    let root_text = root.display().to_string();
    let cache_text = cache.display().to_string();
    for (flag, value) in [
        ("--overlay-src", root_text.clone()),
        ("--overlay-src", stage.display().to_string()),
        ("--tmp-overlay", root_text.clone()),
        ("--tmpfs", root.join("target").display().to_string()),
        ("--tmpfs", root.join(".tx").display().to_string()),
    ] {
        argv.extend([flag.to_string(), value]);
    }
    argv.extend(["--bind".to_string(), cache_text.clone(), cache_text]);
    if let Some(home) = cargo_home {
        let home = home.display().to_string();
        argv.extend(["--bind".to_string(), home.clone(), home]);
    }
    argv.extend([
        "--chdir".to_string(),
        cwd.display().to_string(),
        "--".to_string(),
    ]);
    argv.extend(cmd.iter().cloned());
    argv
}

/// Reads "bubblewrap 0.11.1". A missing patch number counts as 0.
#[must_use]
pub fn parse_bwrap_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split_whitespace().last()?.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().map_or(Some(0), |part| part.parse().ok())?;
    Some((major, minor, patch))
}

pub fn check_bwrap_version(text: &str) -> Result<(), String> {
    let Some((major, minor, _)) = parse_bwrap_version(text) else {
        return Err(format!(
            "cannot read the bwrap version from {:?}",
            text.trim()
        ));
    };
    if (major, minor) >= MIN_VERSION {
        return Ok(());
    }
    Err(format!(
        "tx run needs bubblewrap {}.{} or later, found {major}.{minor}",
        MIN_VERSION.0, MIN_VERSION.1
    ))
}

/// D4: the build cache lives on disk per agent. A value that the caller set,
/// in the given env or in the process env, wins.
fn with_cache_env(
    env: &[(String, String)],
    cache: &Path,
    inherited: Option<&str>,
) -> Vec<(String, String)> {
    let mut merged = env.to_vec();
    let set = inherited.is_some() || env.iter().any(|(key, _)| key == "CARGO_TARGET_DIR");
    if !set {
        merged.push(("CARGO_TARGET_DIR".to_string(), cache.display().to_string()));
    }
    merged
}

/// D5: one run per agent. The OS drops the lock when the process dies, so a
/// SIGKILL leaves no stale lock.
fn acquire_lock(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(format!(
            "another tx run of this agent is already running (lock {})",
            path.display()
        )),
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// Staged files get the default mode: a view cannot carry the executable bit.
fn write_stage(stage: &Path, files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    fs::create_dir_all(stage)
        .map_err(|error| format!("cannot create {}: {error}", stage.display()))?;
    for (path, bytes) in files {
        let dest = stage.join(path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::write(&dest, bytes)
            .map_err(|error| format!("cannot write {}: {error}", dest.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos());
            let path = std::env::temp_dir().join(format!("tx-linux-{name}-{nanos}"));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn argv(with_proc: bool, cargo_home: Option<&Path>) -> Vec<String> {
        bwrap_argv(
            Path::new("/r"),
            Path::new("/r/.tx/run/a/stage"),
            Path::new("/r/.tx/cache/a/target"),
            Path::new("/r/sub"),
            &strings(&["cargo", "test"]),
            with_proc,
            cargo_home,
        )
    }

    #[test]
    fn argv_matches_the_plan_exactly() {
        let expected = strings(&[
            "--die-with-parent",
            "--unshare-pid",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--overlay-src",
            "/r",
            "--overlay-src",
            "/r/.tx/run/a/stage",
            "--tmp-overlay",
            "/r",
            "--tmpfs",
            "/r/target",
            "--tmpfs",
            "/r/.tx",
            "--bind",
            "/r/.tx/cache/a/target",
            "/r/.tx/cache/a/target",
            "--bind",
            "/home/u/.cargo",
            "/home/u/.cargo",
            "--chdir",
            "/r/sub",
            "--",
            "cargo",
            "test",
        ]);
        assert_eq!(argv(true, Some(Path::new("/home/u/.cargo"))), expected);
    }

    #[test]
    fn argv_without_proc_drops_only_the_proc_mount() {
        let with = argv(true, None);
        let without = argv(false, None);
        assert_eq!(without.len() + 2, with.len());
        assert!(!without.iter().any(|arg| arg == "--proc" || arg == "/proc"));
        assert!(without.iter().any(|arg| arg == "--dev"));
    }

    #[test]
    fn version_parser_reads_bwrap_output() {
        assert_eq!(parse_bwrap_version("bubblewrap 0.11.1\n"), Some((0, 11, 1)));
        assert_eq!(parse_bwrap_version("bubblewrap 0.13.1"), Some((0, 13, 1)));
        assert_eq!(parse_bwrap_version("bubblewrap 0.9.0"), Some((0, 9, 0)));
        assert_eq!(parse_bwrap_version("no version here"), None);
    }

    #[test]
    fn old_bwrap_is_refused_and_new_accepted() {
        let refused = check_bwrap_version("bubblewrap 0.9.0").unwrap_err();
        assert!(refused.contains("0.11"), "{refused}");
        assert!(check_bwrap_version("bubblewrap 0.11.1").is_ok());
        assert!(check_bwrap_version("bubblewrap 0.13.1").is_ok());
        assert!(check_bwrap_version("bubblewrap 1.0.0").is_ok());
        assert!(check_bwrap_version("garbage").is_err());
    }

    #[test]
    fn cache_env_is_added_unless_the_caller_set_it() {
        let cache = Path::new("/r/.tx/cache/a/target");
        let added = with_cache_env(&[("X".into(), "1".into())], cache, None);
        assert!(added.contains(&("CARGO_TARGET_DIR".into(), "/r/.tx/cache/a/target".into())));
        let own = [("CARGO_TARGET_DIR".to_string(), "/mine".to_string())];
        assert_eq!(with_cache_env(&own, cache, None), own);
        let inherited = with_cache_env(&[], cache, Some("/theirs"));
        assert!(inherited.is_empty());
    }

    #[test]
    fn lock_is_refused_while_held_and_free_after_drop() {
        let dir = TempDir::new("lock");
        let path = dir.0.join("a.lock");
        let held = acquire_lock(&path).expect("first lock");
        let refused = acquire_lock(&path).unwrap_err();
        assert!(refused.contains("already running"), "{refused}");
        drop(held);
        assert!(acquire_lock(&path).is_ok());
    }

    #[test]
    fn stage_holds_the_files_with_exact_bytes() {
        let dir = TempDir::new("stage");
        let files = vec![
            (PathBuf::from("a.txt"), b"one".to_vec()),
            (PathBuf::from("deep/er/b.bin"), vec![0, 255, 7]),
        ];
        write_stage(&dir.0.join("stage"), &files).expect("stage");
        assert_eq!(fs::read(dir.0.join("stage/a.txt")).unwrap(), b"one");
        assert_eq!(
            fs::read(dir.0.join("stage/deep/er/b.bin")).unwrap(),
            [0, 255, 7]
        );
    }
}
