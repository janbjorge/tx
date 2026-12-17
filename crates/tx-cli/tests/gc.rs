//! End-to-end tests of `tx gc` (ADR-0013).

use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A Git repository with one tracked file `a.txt` and a `tx` workspace.
struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tx-cli-gc-{name}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp repo");
        let repo = Self { dir };
        fs::write(repo.dir.join("a.txt"), "one\ntwo\n").expect("write a.txt");
        repo.git(&["init", "-q"]);
        repo.git(&["add", "a.txt"]);
        repo.git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "-m",
            "start",
        ]);
        assert_eq!(repo.tx(&["init"]).status.code(), Some(0));
        repo
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .stdout(Stdio::null())
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }

    fn tx(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tx"))
            .current_dir(&self.dir)
            .env_remove("TX_AGENT")
            .env_remove("TX_ROOT")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .args(args)
            .output()
            .expect("run tx")
    }

    fn view(&self, agent: &str) -> PathBuf {
        self.dir.join(".tx").join("views").join(agent)
    }

    /// Make a view by hand, so that the test needs no `tx run`.
    fn plant_view(&self, agent: &str) -> PathBuf {
        let view = self.view(agent);
        fs::create_dir_all(view.join("tree")).expect("create view");
        fs::write(view.join("tree").join("a.txt"), "copy\n").expect("write copy");
        view
    }

    fn gc(&self, args: &[&str]) -> Output {
        let mut full = vec!["gc"];
        full.extend_from_slice(args);
        self.tx(&full)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A directory outside the repository, with one file that must survive.
fn outside(name: &str) -> (PathBuf, PathBuf) {
    let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("tx-cli-gc-out-{name}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&dir).expect("create outside dir");
    let file = dir.join("keep.txt");
    fs::write(&file, "keep\n").expect("write outside file");
    (dir, file)
}

#[test]
fn removes_all_views_and_reports() {
    let repo = Repo::new("all");
    repo.plant_view("A");
    repo.plant_view("B");

    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "tx gc: removed 2 views\n");
    assert_eq!(text(&out.stdout), "");
    assert!(!repo.view("A").exists());
    assert!(!repo.view("B").exists());
}

#[test]
fn a_locked_view_stays_and_is_named() {
    let repo = Repo::new("locked");
    let held = repo.plant_view("A");
    repo.plant_view("B");
    let lock = File::create(held.join("lock")).expect("create lock");
    lock.lock().expect("hold lock");

    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stderr),
        "tx gc: removed 1 view; skipped 1 in use (A)\n"
    );
    assert!(repo.view("A").join("tree").join("a.txt").exists());
    assert!(!repo.view("B").exists());

    drop(lock);
    let again = repo.gc(&[]);
    assert_eq!(text(&again.stderr), "tx gc: removed 1 view\n");
    assert!(!repo.view("A").exists());
}

#[test]
fn agent_flag_removes_one_view() {
    let repo = Repo::new("one");
    repo.plant_view("A");
    repo.plant_view("B");

    let out = repo.tx(&["--agent", "A", "gc"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!repo.view("A").exists());
    assert!(repo.view("B").exists());
}

#[test]
fn symlink_in_place_of_a_view_is_unlinked_only() {
    let repo = Repo::new("link");
    let (outside_dir, keep) = outside("link");
    fs::create_dir_all(repo.dir.join(".tx").join("views")).expect("create views");
    symlink(&outside_dir, repo.view("C")).expect("plant symlink");

    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(fs::symlink_metadata(repo.view("C")).is_err());
    assert!(keep.exists());
    let _ = fs::remove_dir_all(&outside_dir);
}

#[test]
fn symlink_inside_a_view_does_not_reach_its_target() {
    let repo = Repo::new("inner");
    let view = repo.plant_view("A");
    let (outside_dir, keep) = outside("inner");
    symlink(&outside_dir, view.join("tree").join("dir-link")).expect("plant dir link");
    symlink(&keep, view.join("tree").join("file-link")).expect("plant file link");
    symlink(&outside_dir, view.join("lock-target")).expect("plant link");

    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!view.exists());
    assert!(keep.exists());
    let _ = fs::remove_dir_all(&outside_dir);
}

#[test]
fn symlink_as_lock_file_is_not_locked_through() {
    let repo = Repo::new("lock-link");
    let view = repo.plant_view("A");
    let (outside_dir, keep) = outside("lock-link");
    symlink(&keep, view.join("lock")).expect("plant lock link");

    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!view.exists());
    assert_eq!(fs::read(&keep).expect("read outside file"), b"keep\n");
    let _ = fs::remove_dir_all(&outside_dir);
}

#[test]
fn leftover_temporary_entries_are_removed() {
    let repo = Repo::new("leftover");
    let views = repo.dir.join(".tx").join("views");
    fs::create_dir_all(views.join(".tx-tmp-gc-1-0").join("tree")).expect("plant leftover");
    fs::write(views.join(".tx-tmp-gc-1-0").join("tree").join("x"), "x").expect("write");
    repo.plant_view("A");

    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stderr),
        "tx gc: removed 1 view; cleaned 1 leftover\n"
    );
    assert!(!views.join(".tx-tmp-gc-1-0").exists());
}

#[test]
fn invalid_agent_name_fails_and_deletes_nothing() {
    let repo = Repo::new("invalid");
    repo.plant_view("A");

    let out = repo.tx(&["--agent", "a/b", "gc"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(text(&out.stderr).starts_with("tx gc: the agent name"));
    assert!(repo.view("A").exists());
}

#[test]
fn no_views_is_not_an_error() {
    let repo = Repo::new("none");
    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(text(&out.stderr), "tx gc: removed 0 views\n");
}

#[cfg(target_os = "macos")]
#[test]
fn run_rebuilds_a_view_that_gc_removed() {
    let repo = Repo::new("rebuild");
    for agent in ["A", "B"] {
        let out = repo.tx(&["--agent", agent, "run", "--", "true"]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert!(repo.view(agent).exists());
    }

    let out = repo.gc(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "tx gc: removed 2 views\n");
    assert!(!repo.view("A").exists());
    assert!(!repo.view("B").exists());

    let out = repo.tx(&["--agent", "A", "run", "--", "cat", "a.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "one\ntwo\n");
}
