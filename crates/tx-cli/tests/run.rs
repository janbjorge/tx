//! End-to-end tests of `tx run` (ADR-0013). Only macOS has a backend yet.
#![cfg(target_os = "macos")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

const SIGINT: i32 = 2;
const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

/// A Git repository with one tracked file `a.txt` and a `tx` workspace.
struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tx-cli-run-{name}-{}-{seq}", std::process::id()));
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
        assert_eq!(repo.tx(None, &["init"], "").status.code(), Some(0));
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

    fn command(&self, agent: Option<&str>, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tx"));
        cmd.current_dir(&self.dir)
            .env_remove("TX_AGENT")
            .env_remove("TX_ROOT")
            .env_remove("CLAUDE_CODE_SESSION_ID");
        if let Some(name) = agent {
            cmd.args(["--agent", name]);
        }
        cmd.args(args);
        cmd
    }

    fn tx(&self, agent: Option<&str>, args: &[&str], stdin: &str) -> Output {
        use std::io::Write;
        let mut child = self
            .command(agent, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn tx");
        let mut pipe = child.stdin.take().expect("stdin pipe");
        pipe.write_all(stdin.as_bytes()).expect("write stdin");
        drop(pipe);
        child.wait_with_output().expect("wait for tx")
    }

    fn run(&self, agent: &str, argv: &[&str]) -> Output {
        let mut full = vec!["run", "--"];
        full.extend_from_slice(argv);
        self.tx(Some(agent), &full, "")
    }

    fn disk(&self, rel: &str) -> Vec<u8> {
        fs::read(self.dir.join(rel)).expect("read file on disk")
    }

    /// Stage the change of line 2 of `a.txt` to `TWO` as `agent`.
    fn stage_upper(&self, agent: &str) {
        let program = "replace\n  file\n    | a.txt\n  target\n    | line\n  where\n    | two\n  with\n    | TWO\nend\n";
        let out = self.tx(Some(agent), &["exec"], program);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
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

fn diff_of(repo: &Repo, agent: &str) -> String {
    let out = repo.tx(None, &["diff", "--by", agent], "");
    assert_eq!(out.status.code(), Some(0));
    text(&out.stdout)
}

#[test]
fn command_sees_staged_edits_of_its_agent_only() {
    let repo = Repo::new("view");
    repo.stage_upper("A");
    let before = repo.disk("a.txt");

    let seen = repo.run("A", &["cat", "a.txt"]);
    assert_eq!(seen.status.code(), Some(0));
    assert_eq!(text(&seen.stdout), "one\nTWO\n");
    assert_eq!(
        text(&seen.stderr),
        "",
        "no tx text on success without changes"
    );
    assert_eq!(
        repo.disk("a.txt"),
        before,
        "the file on disk must not change"
    );

    let other = repo.run("B", &["cat", "a.txt"]);
    assert_eq!(text(&other.stdout), "one\ntwo\n");
}

#[test]
fn exit_code_of_the_command_passes_through() {
    let repo = Repo::new("code");
    let out = repo.run("A", &["sh", "-c", "exit 3"]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(text(&out.stdout), "");
    assert_eq!(repo.run("A", &["true"]).status.code(), Some(0));
}

#[test]
fn missing_program_exits_127() {
    let repo = Repo::new("missing");
    let out = repo.run("A", &["tx-no-such-program"]);
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(text(&out.stdout), "");
}

#[test]
fn program_that_cannot_run_exits_126() {
    let repo = Repo::new("noexec");
    let script = repo.dir.join("plain.sh");
    fs::write(&script, "#!/bin/sh\n").expect("write script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).expect("chmod");
    let out = repo.run("A", &["./plain.sh"]);
    assert_eq!(out.status.code(), Some(126));
}

#[test]
fn tx_failure_before_the_command_starts_exits_125() {
    let repo = Repo::new("early");
    let out = repo.run("a/b", &["echo", "never"]);
    assert_eq!(out.status.code(), Some(125));
    assert_eq!(text(&out.stdout), "", "the command must not run");
    assert!(
        text(&out.stderr).starts_with("tx run:"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn command_stopped_by_a_signal_ends_tx_by_the_same_signal() {
    let repo = Repo::new("signal");
    let out = repo.run("A", &["sh", "-c", "kill -TERM $$"]);
    assert_eq!(out.status.signal(), Some(SIGTERM), "{:?}", out.status);
}

#[test]
fn command_stopped_by_sigkill_ends_tx_by_sigkill() {
    let repo = Repo::new("sigkill");
    let out = repo.run("A", &["sh", "-c", "kill -KILL $$"]);
    assert_eq!(out.status.signal(), Some(SIGKILL), "{:?}", out.status);
}

#[test]
fn command_starts_in_the_same_subfolder_of_the_view() {
    let repo = Repo::new("cwd");
    fs::create_dir_all(repo.dir.join("sub")).expect("create sub");
    fs::write(repo.dir.join("sub/b.txt"), "bee\n").expect("write b.txt");
    repo.git(&["add", "sub/b.txt"]);
    let out = repo
        .command(Some("A"), &["run", "--", "cat", "b.txt"])
        .current_dir(repo.dir.join("sub"))
        .output()
        .expect("run tx");
    assert_eq!(text(&out.stdout), "bee\n", "{}", text(&out.stderr));
}

#[test]
fn write_back_stages_a_tracked_file_and_leaves_the_disk() {
    let repo = Repo::new("back");
    let before = repo.disk("a.txt");
    let out = repo.run("A", &["sh", "-c", "printf 'new\\n' > a.txt"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    assert_eq!(text(&out.stderr), "tx run: staged a.txt\n");
    assert_eq!(
        repo.disk("a.txt"),
        before,
        "the file on disk must not change"
    );
    let diff = diff_of(&repo, "A");
    assert!(diff.contains("+new"), "{diff}");
    assert!(diff.contains("-one"), "{diff}");
}

#[test]
fn write_back_ignores_untracked_files() {
    let repo = Repo::new("untracked");
    let out = repo.run("A", &["sh", "-c", "printf 'x\\n' > made.txt"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(text(&out.stderr), "");
    assert!(!diff_of(&repo, "A").contains("made.txt"));
    assert!(!repo.dir.join("made.txt").exists());
}

#[test]
fn write_back_runs_when_the_command_fails() {
    let repo = Repo::new("failed");
    let out = repo.run("A", &["sh", "-c", "printf 'new\\n' > a.txt; exit 3"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(diff_of(&repo, "A").contains("+new"));
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn wait_for_end(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let mut status = None;
    wait_until(limit, || {
        status = child.try_wait().expect("poll tx");
        status.is_some()
    });
    status
}

#[test]
fn sigint_reaches_the_command_and_ends_tx() {
    let repo = Repo::new("sigint");
    let marks = repo.dir.join("marks");
    fs::create_dir_all(&marks).expect("create marks dir");
    let (ready, hit) = (marks.join("ready"), marks.join("hit"));
    // The trap proves that the command got SIGINT. It then dies by SIGINT.
    let script = format!(
        "trap 'echo hit > {hit}; trap - INT; kill -INT $$' INT; echo ok > {ready}; while :; do sleep 0.1; done",
        hit = hit.display(),
        ready = ready.display(),
    );
    let mut child = repo
        .command(Some("A"), &["run", "--", "sh", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn tx run");
    assert!(
        wait_until(Duration::from_secs(20), || ready.exists()),
        "the command did not start"
    );
    send_sigint(&child);
    let status = wait_for_end(&mut child, Duration::from_secs(5));
    if status.is_none() {
        let _ = child.kill();
    }
    let status = status.expect("tx must end after SIGINT");
    assert!(hit.exists(), "the command did not get SIGINT");
    assert!(
        status.signal() == Some(SIGINT) || status.code() == Some(128 + SIGINT),
        "{status:?}"
    );
}

fn send_sigint(child: &Child) {
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("run kill");
    assert!(status.success());
}
