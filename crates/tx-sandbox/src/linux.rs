//! Linux backend: bubblewrap overlay (ADR-0014, D4 to D8).
//!
//! The view is a tmpfs overlay at the repository path inside bubblewrap. The
//! lower layers are the repository and a stage dir that holds the staged
//! files. The kernel frees the overlay when the last process in the sandbox
//! ends.

use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use tx_app::Sandbox;
use tx_domain::view::ViewSpec;

use crate::run_common::{
    acquire_lock, check_agent, chosen_target, refuse_symlinks, target_env, view_stamps,
};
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
    let base = stage_base(std::env::var_os("XDG_RUNTIME_DIR"));
    base.join(format!("tx-run-{agent}-{:016x}", hasher.finish()))
}

/// The private runtime dir of the user when it is set, else the temp dir.
/// In a shared temp dir another user can take the stage name first and
/// block every run.
fn stage_base(runtime: Option<OsString>) -> PathBuf {
    let Some(dir) = runtime.map(PathBuf::from) else {
        return std::env::temp_dir();
    };
    if dir.is_absolute() {
        dir
    } else {
        std::env::temp_dir()
    }
}

impl Sandbox for LinuxSandbox {
    fn run(
        &self,
        spec: &ViewSpec,
        cmd: &[String],
        env: &[(String, String)],
    ) -> Result<i32, String> {
        let agent = self.agent.as_str();
        check_agent(agent)?;
        refuse_symlinks(&self.root, agent)?;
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
        let _lock = acquire_lock(&run_dir.join(format!("{agent}.lock")), agent)?;
        // The lock is ours, so a stage dir that is left over belongs to a dead run.
        let stage = stage_dir(&self.root, agent);
        let _ = fs::remove_dir_all(&stage);
        let _guard = StageGuard(stage.clone());
        let cache = self.root.join(".tx/cache").join(agent).join("target");
        let stamps = view_stamps(&self.root, &cache.with_file_name("view-mtimes"), spec)?;
        write_stage(&self.root, &stage, spec.files())?;
        for (path, mode) in spec.modes() {
            fs::set_permissions(stage.join(path), Permissions::from_mode(*mode))
                .map_err(|error| format!("cannot set the mode of {}: {error}", path.display()))?;
        }

        stamp_stage(&self.root, &stage, &stamps)?;
        let inherited = std::env::var_os("CARGO_TARGET_DIR");
        // Outside the repository the view is read-only, so the cache dir is bound writable.
        let target = chosen_target(env, inherited.clone())
            .map_or_else(|| cache.clone(), |dir| self.cwd.join(dir));
        fs::create_dir_all(&target)
            .map_err(|error| format!("cannot create {}: {error}", target.display()))?;
        check_target(&self.root, &self.cwd, &target)?;

        let with_proc = std::env::var_os(NO_PROC_VAR).is_none_or(|value| value != "1");
        let mut command = vec!["bwrap".to_string()];
        command.extend(bwrap_argv(
            &self.root,
            &stage,
            &target,
            &self.cwd,
            spec.hidden(),
            with_proc,
            &home_args(user_home(&self.root).as_deref(), cargo_home().as_deref()),
        ));
        command.extend(remove_first(&self.root, spec.removed()));
        command.extend(cmd.iter().cloned());
        let env = target_env(env, &cache, inherited);
        Ok(supervisor::run(&command, &self.root, &env))
    }
}

/// The home of the user, unless it is the whole disk or the repository already
/// covers it.
fn user_home(root: &Path) -> Option<PathBuf> {
    let home = fs::canonicalize(std::env::var_os("HOME")?).ok()?;
    let usable = home.is_dir() && home.parent().is_some() && !home.starts_with(root);
    usable.then_some(home)
}

/// The cargo home whose `registry`, `git` and lock file the view binds writable: `CARGO_HOME`,
/// else `$HOME/.cargo`. Creates those three, because bwrap fails on a missing source.
/// None when the directory does not exist.
fn cargo_home() -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))?;
    if !home.is_dir() {
        return None;
    }
    prepare_cargo_home(&home)?;
    Some(home)
}

/// The cache dir is bound writable over the view. A dir that holds the
/// repository or the start dir would put every write of the command on disk.
fn check_target(root: &Path, cwd: &Path, target: &Path) -> Result<(), String> {
    let canonical = |path: &Path| {
        fs::canonicalize(path).map_err(|error| format!("cannot open {}: {error}", path.display()))
    };
    let target_dir = canonical(target)?;
    if canonical(root)?.starts_with(&target_dir) || canonical(cwd)?.starts_with(&target_dir) {
        return Err(format!(
            "CARGO_TARGET_DIR {} holds the repository or the start dir, so the command would write to disk",
            target.display()
        ));
    }
    Ok(())
}

/// The only paths in the cargo home that the view binds writable: the dirs below and
/// the lock file. A write to the rest (`bin`, `env`, `config.toml`, ...) never
/// reaches the disk: a command must not plant a binary or change the config of the
/// user, even in a file that does not exist yet.
const CARGO_HOME_DIRS: [&str; 2] = ["registry", "git"];

/// Cargo takes an exclusive lock on this file when it downloads crates. It is bound
/// as a file, so it must exist as one.
const CARGO_HOME_LOCK: &str = ".package-cache";

/// Creates the dirs as dirs and the lock as an empty file, when missing. Keeps content.
fn prepare_cargo_home(home: &Path) -> Option<()> {
    for name in CARGO_HOME_DIRS {
        fs::create_dir_all(home.join(name)).ok()?;
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join(CARGO_HOME_LOCK))
        .ok()?;
    Some(())
}

/// The mounts for the home dirs. Tools keep caches in the home of the user, so
/// it gets a memory overlay of its own. The downloads of cargo stay on disk.
fn home_args(user: Option<&Path>, cargo: Option<&Path>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(home) = user {
        let home = home.display().to_string();
        args.extend(["--overlay-src".to_string(), home.clone()]);
        args.extend(["--tmp-overlay".to_string(), home]);
    }
    if let Some(home) = cargo {
        let home = home.display().to_string();
        for name in CARGO_HOME_DIRS.into_iter().chain([CARGO_HOME_LOCK]) {
            let path = format!("{home}/{name}");
            args.extend(["--bind".to_string(), path.clone(), path]);
        }
    }
    args
}

/// The bubblewrap arguments for one run, up to the `--` before the command.
/// The later --overlay-src is on top of the earlier one, so staged files
/// shadow the repository. Each hidden name gets an empty tmpfs. The mounts of
/// `homes` come first, because the repository is often below a home.
#[must_use]
pub fn bwrap_argv(
    root: &Path,
    stage: &Path,
    cache: &Path,
    cwd: &Path,
    hidden: &[String],
    with_proc: bool,
    homes: &[String],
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
    argv.extend_from_slice(homes);
    let root_text = root.display().to_string();
    let cache_text = cache.display().to_string();
    for (flag, value) in [
        ("--overlay-src", root_text.clone()),
        ("--overlay-src", stage.display().to_string()),
        ("--tmp-overlay", root_text),
    ] {
        argv.extend([flag.to_string(), value]);
    }
    for name in hidden {
        argv.extend(["--tmpfs".to_string(), root.join(name).display().to_string()]);
    }
    argv.extend(["--bind".to_string(), cache_text.clone(), cache_text]);
    argv.extend([
        "--chdir".to_string(),
        cwd.display().to_string(),
        "--".to_string(),
    ]);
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

/// Gives each stamped path its mtime in the view. A file that is not staged
/// gets a copy of the disk file in the stage, so the disk stays as it is. A
/// folder needs no copy, because the overlay merges it with the one on disk.
fn stamp_stage(root: &Path, stage: &Path, stamps: &[(PathBuf, SystemTime)]) -> Result<(), String> {
    for (path, mtime) in stamps {
        let dest = stage.join(path);
        let failed = |error: std::io::Error| format!("cannot stage {}: {error}", dest.display());
        if !dest.exists() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(failed)?;
            }
            let disk = root.join(path);
            if disk.is_dir() {
                fs::create_dir(&dest).map_err(failed)?;
            } else {
                // fs::copy also keeps the mode.
                fs::copy(disk, &dest).map_err(failed)?;
            }
        }
        // A read handle sets the time of a file that its mode keeps read-only.
        fs::File::open(&dest)
            .and_then(|file| file.set_modified(*mtime))
            .map_err(failed)?;
    }
    Ok(())
}

/// A staged file keeps the mode of the repository file it replaces, so an
/// edited script stays executable. A new file gets 0644.
///
/// The stage dir is created with mode 0700 and must not exist yet. A dir that
/// another user made first in a shared temp dir would put its files over the
/// repository.
fn write_stage(root: &Path, stage: &Path, files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(stage)
        .map_err(|error| format!("cannot create {}: {error}", stage.display()))?;
    for (path, bytes) in files {
        let dest = stage.join(path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::write(&dest, bytes)
            .map_err(|error| format!("cannot write {}: {error}", dest.display()))?;
        let mode =
            fs::metadata(root.join(path)).map_or(0o644, |meta| meta.permissions().mode() & 0o777);
        fs::set_permissions(&dest, Permissions::from_mode(mode))
            .map_err(|error| format!("cannot set the mode of {}: {error}", dest.display()))?;
    }
    Ok(())
}

/// A shell that removes the files in the view and then becomes the command.
/// The stage cannot hold the whiteouts: in a container the temp dir is often
/// an overlay, and an overlay refuses to make one.
fn remove_first(root: &Path, removed: &[PathBuf]) -> Vec<String> {
    if removed.is_empty() {
        return Vec::new();
    }
    let mut script = String::from("rm -f --");
    for path in removed {
        let path = root.join(path).display().to_string();
        script.push_str(" '");
        script.push_str(&path.replace('\'', r"'\''"));
        script.push('\'');
    }
    script.push_str(" && exec \"$@\"");
    ["/bin/sh", "-c", &script, "sh"].map(String::from).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn removed_files_go_before_the_command_with_quoted_names() {
        let root = Path::new("/r");
        assert_eq!(remove_first(root, &[]), Vec::<String>::new());
        let command = remove_first(root, &["a b".into(), "it's".into()]);
        let script = r#"rm -f -- '/r/a b' '/r/it'\''s' && exec "$@""#;
        assert_eq!(command, ["/bin/sh", "-c", script, "sh"]);
    }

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

    fn argv(with_proc: bool, user_home: Option<&Path>, cargo_home: Option<&Path>) -> Vec<String> {
        let mut argv = bwrap_argv(
            Path::new("/r"),
            Path::new("/r/.tx/run/a/stage"),
            Path::new("/r/.tx/cache/a/target"),
            Path::new("/r/sub"),
            &strings(&["target", ".tx"]),
            with_proc,
            &home_args(user_home, cargo_home),
        );
        argv.extend(strings(&["cargo", "test"]));
        argv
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
            "/home/u",
            "--tmp-overlay",
            "/home/u",
            "--bind",
            "/home/u/.cargo/registry",
            "/home/u/.cargo/registry",
            "--bind",
            "/home/u/.cargo/git",
            "/home/u/.cargo/git",
            "--bind",
            "/home/u/.cargo/.package-cache",
            "/home/u/.cargo/.package-cache",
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
            "--chdir",
            "/r/sub",
            "--",
            "cargo",
            "test",
        ]);
        let (home, cargo) = (Path::new("/home/u"), Path::new("/home/u/.cargo"));
        assert_eq!(argv(true, Some(home), Some(cargo)), expected);
    }

    #[test]
    fn cargo_home_gets_its_dirs_and_an_empty_lock_file() {
        let dir = TempDir::new("cargo-home");
        assert!(prepare_cargo_home(&dir.0).is_some());
        assert!(dir.0.join("registry").is_dir());
        assert!(dir.0.join("git").is_dir());
        assert!(dir.0.join(".package-cache").is_file());
        // A second call keeps what the first one made, lock content included.
        fs::write(dir.0.join(".package-cache"), "kept").unwrap();
        assert!(prepare_cargo_home(&dir.0).is_some());
        assert_eq!(fs::read(dir.0.join(".package-cache")).unwrap(), b"kept");
        assert!(!dir.0.join("bin").exists() && !dir.0.join("config.toml").exists());
    }

    #[test]
    fn argv_without_proc_drops_only_the_proc_mount() {
        let with = argv(true, None, None);
        let without = argv(false, None, None);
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
    fn stage_holds_the_files_with_exact_bytes() {
        let dir = TempDir::new("stage");
        let files = vec![
            (PathBuf::from("a.txt"), b"one".to_vec()),
            (PathBuf::from("deep/er/b.bin"), vec![0, 255, 7]),
        ];
        write_stage(&dir.0, &dir.0.join("stage"), &files).expect("stage");
        assert_eq!(fs::read(dir.0.join("stage/a.txt")).unwrap(), b"one");
        assert_eq!(
            fs::read(dir.0.join("stage/deep/er/b.bin")).unwrap(),
            [0, 255, 7]
        );
    }

    #[test]
    fn a_staged_file_keeps_the_mode_of_the_repository_file() {
        let dir = TempDir::new("mode");
        fs::write(dir.0.join("run.sh"), "old").unwrap();
        fs::set_permissions(dir.0.join("run.sh"), Permissions::from_mode(0o755)).unwrap();
        let files = vec![
            (PathBuf::from("run.sh"), b"new".to_vec()),
            (PathBuf::from("fresh.txt"), b"x".to_vec()),
        ];
        write_stage(&dir.0, &dir.0.join("stage"), &files).expect("stage");
        let mode = |name: &str| {
            let meta = fs::metadata(dir.0.join("stage").join(name)).unwrap();
            meta.permissions().mode() & 0o777
        };
        assert_eq!(mode("run.sh"), 0o755);
        assert_eq!(mode("fresh.txt"), 0o644);
    }

    #[test]
    fn a_stamped_file_gets_its_time_in_the_stage_and_not_on_disk() {
        let dir = TempDir::new("stamp");
        let disk = dir.0.join("a.rs");
        fs::write(&disk, "disk").unwrap();
        let before = fs::metadata(&disk).unwrap().modified().unwrap();
        let stage = dir.0.join("stage");
        write_stage(&dir.0, &stage, &[]).expect("stage");
        let shown = before + std::time::Duration::from_secs(60);
        stamp_stage(&dir.0, &stage, &[(PathBuf::from("a.rs"), shown)]).expect("stamp");
        let staged = fs::metadata(stage.join("a.rs"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(staged, shown);
        assert_eq!(fs::metadata(&disk).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn a_stamped_folder_shows_its_time_and_holds_no_copies() {
        let dir = TempDir::new("stamp-folder");
        write_stage(&dir.0, &dir.0.join("stage"), &[]).expect("stage");
        fs::create_dir(dir.0.join("sql")).unwrap();
        fs::write(dir.0.join("sql/a.sql"), "disk").unwrap();
        let shown = SystemTime::now() + std::time::Duration::from_secs(60);
        let stage = dir.0.join("stage");
        stamp_stage(&dir.0, &stage, &[(PathBuf::from("sql"), shown)]).expect("stamp");
        let folder = stage.join("sql");
        assert_eq!(fs::metadata(&folder).unwrap().modified().unwrap(), shown);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    }

    #[test]
    fn a_stage_dir_that_already_exists_is_refused() {
        let dir = TempDir::new("exists");
        let stage = dir.0.join("stage");
        fs::create_dir(&stage).unwrap();
        let refused = write_stage(&dir.0, &stage, &[]).unwrap_err();
        assert!(refused.contains("cannot create"), "{refused}");
    }

    #[test]
    fn a_cache_dir_that_holds_the_repository_or_the_start_dir_is_refused() {
        let dir = TempDir::new("target");
        let root = dir.0.join("repo");
        let cwd = root.join("sub");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::create_dir_all(dir.0.join("elsewhere")).unwrap();
        for bad in [dir.0.clone(), root.clone(), cwd.clone(), cwd.join("..")] {
            let refused = check_target(&root, &cwd, &bad).unwrap_err();
            assert!(refused.contains("holds the repository"), "{refused}");
        }
        assert!(check_target(&root, &cwd, &root.join("target")).is_ok());
        assert!(check_target(&root, &cwd, &dir.0.join("elsewhere")).is_ok());
    }

    #[test]
    fn the_stage_is_in_the_runtime_dir_of_the_user_when_it_is_set() {
        let runtime = Some(OsString::from("/run/user/1000"));
        assert_eq!(stage_base(runtime), PathBuf::from("/run/user/1000"));
        for unusable in [None, Some(OsString::new()), Some(OsString::from("run"))] {
            assert_eq!(stage_base(unusable), std::env::temp_dir());
        }
    }
}
