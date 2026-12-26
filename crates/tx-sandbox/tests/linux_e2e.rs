//! Linux backend end to end: real bubblewrap. Run through
//! `just run-e2e-linux` (Docker, ubuntu:26.04, uid 1000).
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tx_app::Sandbox;
use tx_domain::view::ViewSpec;
use tx_sandbox::linux::{LinuxSandbox, stage_dir};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!("tx-e2e-{name}-{nanos}"));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sh(script: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

fn write_file(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
}

fn repo(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    write_file(&dir.0, "a.txt", "A\n");
    write_file(&dir.0, "sub/b.txt", "B\n");
    write_file(&dir.0, "target/junk", "x");
    write_file(&dir.0, ".tx/state.db", "db");
    dir
}

fn spec(files: &[(&str, &str)]) -> ViewSpec {
    let staged = files
        .iter()
        .map(|(path, text)| (PathBuf::from(path), text.as_bytes().to_vec()))
        .collect();
    ViewSpec::new(staged, Vec::new(), vec!["target".into(), ".tx".into()]).expect("spec")
}

fn sandbox(root: &Path, agent: &str) -> LinuxSandbox {
    LinuxSandbox::new(root.to_path_buf(), agent.into(), root.to_path_buf())
}

/// Everything on disk outside .tx: path to (kind, size, mode, mtime ns, bytes).
type Stamp = (bool, u64, u32, i64, i64, Vec<u8>);

fn snapshot(root: &Path) -> BTreeMap<String, Stamp> {
    let mut seen = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            let rel = path
                .strip_prefix(root)
                .expect("prefix")
                .display()
                .to_string();
            if rel == ".tx" {
                continue;
            }
            let meta = fs::symlink_metadata(&path).expect("lstat");
            let is_dir = meta.is_dir();
            let bytes = if is_dir {
                Vec::new()
            } else {
                fs::read(&path).expect("read")
            };
            let stamp = (
                is_dir,
                meta.len(),
                meta.mode(),
                meta.mtime(),
                meta.mtime_nsec(),
                bytes,
            );
            seen.insert(rel, stamp);
            if is_dir {
                todo.push(path);
            }
        }
    }
    seen
}

fn cache_file(root: &Path, agent: &str, name: &str) -> String {
    let path = root.join(".tx/cache").join(agent).join("target").join(name);
    fs::read_to_string(path).unwrap_or_default()
}

fn pgrep(pattern: &str) -> bool {
    Command::new("pgrep")
        .args(["-f", pattern])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn bwrap_running() -> bool {
    Command::new("pgrep")
        .args(["-x", "bwrap"])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "timed out waiting for {what}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn shmem_kb() -> u64 {
    let meminfo = fs::read_to_string("/proc/meminfo").expect("meminfo");
    let line = meminfo
        .lines()
        .find(|line| line.starts_with("Shmem:"))
        .expect("Shmem");
    line.split_whitespace()
        .nth(1)
        .expect("value")
        .parse()
        .expect("number")
}

/// Runs the sandbox in a child copy of this test binary, so a test can signal
/// or SIGKILL the runner. See `runner_helper`.
fn spawn_runner(root: &Path, agent: &str, script: &str) -> Child {
    Command::new(std::env::current_exe().expect("exe"))
        .args([
            "--exact",
            "runner_helper",
            "--ignored",
            "--test-threads=1",
            "--nocapture",
        ])
        .env("TX_E2E_ROOT", root)
        .env("TX_E2E_AGENT", agent)
        .env("TX_E2E_SCRIPT", script)
        .stdout(Stdio::null())
        .spawn()
        .expect("spawn runner")
}

fn signal(child: &Child, name: &str) {
    let status = Command::new("kill")
        .arg(format!("-{name}"))
        .arg(child.id().to_string())
        .status();
    assert!(status.expect("kill").success());
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn runner_helper() {
    let (Ok(root), Ok(agent), Ok(script)) = (
        std::env::var("TX_E2E_ROOT"),
        std::env::var("TX_E2E_AGENT"),
        std::env::var("TX_E2E_SCRIPT"),
    ) else {
        return;
    };
    let result = sandbox(Path::new(&root), &agent).run(&spec(&[]), &sh(&script), &[]);
    match result {
        Ok(code) => std::process::exit(code),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(99);
        }
    }
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn exit_code_passes_through() {
    let dir = repo("exit");
    assert_eq!(
        sandbox(&dir.0, "a").run(&spec(&[]), &sh("exit 7"), &[]),
        Ok(7)
    );
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn a_removed_file_is_absent_in_the_view_only() {
    let dir = repo("removed");
    let before = snapshot(&dir.0);
    let view = |removed: &[&str]| {
        let removed = removed.iter().map(PathBuf::from).collect();
        ViewSpec::new(Vec::new(), removed, vec![".tx".into()]).expect("spec")
    };
    let gone = view(&["a.txt", "sub/b.txt"]);
    let script =
        "test ! -e a.txt && test -z \"$(ls sub)\" && echo again > a.txt && cat a.txt && exit 7";
    // The second run reads the mtime record that the first one wrote.
    for _ in 0..2 {
        assert_eq!(sandbox(&dir.0, "a").run(&gone, &sh(script), &[]), Ok(7));
    }
    let back = sandbox(&dir.0, "a").run(&view(&[]), &sh("cat a.txt sub/b.txt"), &[]);
    assert_eq!(back, Ok(0));
    assert_eq!(snapshot(&dir.0), before);
    assert!(!stage_dir(&dir.0, "a").exists());
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn a_renamed_script_stays_executable() {
    let dir = repo("renamed");
    let files = vec![(PathBuf::from("bin/new.sh"), b"#!/bin/sh\nexit 7\n".to_vec())];
    let view = ViewSpec::new(files, vec!["a.txt".into()], vec![".tx".into()]).expect("spec");
    let view = view.with_modes([(PathBuf::from("bin/new.sh"), 0o755)].into());
    let code = sandbox(&dir.0, "a").run(&view, &sh("test ! -e a.txt && bin/new.sh"), &[]);
    assert_eq!(code, Ok(7));
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn view_is_disk_plus_staged_without_target_and_tx() {
    let dir = repo("view");
    let staged = spec(&[("a.txt", "A-staged\n"), ("new/c.txt", "C\n")]);
    let script = "find . -path ./.tx -prune -o -path ./target -prune -o -type f -print | sort \
        | while read f; do printf '%s:%s\\n' \"$f\" \"$(cat \"$f\")\"; done > \"$CARGO_TARGET_DIR/listing\"; \
        test ! -e target/junk && test ! -e .tx/state.db && test -d target";
    assert_eq!(sandbox(&dir.0, "a").run(&staged, &sh(script), &[]), Ok(0));
    let listing = cache_file(&dir.0, "a", "listing");
    assert_eq!(listing, "./a.txt:A-staged\n./new/c.txt:C\n./sub/b.txt:B\n");
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn writes_never_reach_disk() {
    let dir = repo("writes");
    let before = snapshot(&dir.0);
    let script = "echo w > a.txt; rm sub/b.txt; mkdir newdir; echo x > newdir/f; \
        echo y > target/zz; echo z > .tx/zz; touch sub";
    assert_eq!(
        sandbox(&dir.0, "a").run(&spec(&[("a.txt", "S")]), &sh(script), &[]),
        Ok(0)
    );
    assert_eq!(snapshot(&dir.0), before);
    assert!(
        !stage_dir(&dir.0, "a").exists(),
        "stage dir must be removed"
    );
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn sigint_gives_130_and_leaves_nothing() {
    let dir = repo("sigint");
    let mut runner = spawn_runner(&dir.0, "a", "sleep 31337");
    wait_for("the sandbox command", || pgrep("^sleep 31337$"));
    let sent = Instant::now();
    signal(&runner, "INT");
    let status = runner.wait().expect("wait");
    assert_eq!(status.code(), Some(130));
    assert!(sent.elapsed() < Duration::from_secs(2));
    wait_for("the sandbox to vanish", || !pgrep("^sleep 31337$"));
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn second_run_of_the_same_agent_is_refused() {
    let dir = repo("lock");
    let mut runner = spawn_runner(&dir.0, "dup", "sleep 31339");
    wait_for("the first run", || pgrep("^sleep 31339$"));
    let refused = sandbox(&dir.0, "dup")
        .run(&spec(&[]), &sh("exit 0"), &[])
        .unwrap_err();
    assert!(
        refused.contains("already has a run in progress"),
        "{refused}"
    );
    signal(&runner, "TERM");
    assert_eq!(runner.wait().expect("wait").code(), Some(143));
    assert_eq!(
        sandbox(&dir.0, "dup").run(&spec(&[]), &sh("exit 0"), &[]),
        Ok(0)
    );
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn sigkill_of_the_runner_leaves_no_process_and_frees_memory() {
    let dir = repo("kill");
    let before = shmem_kb();
    let mut runner = spawn_runner(
        &dir.0,
        "a",
        "dd if=/dev/zero of=big bs=1M count=40 2>/dev/null; sleep 31338",
    );
    wait_for("the sandbox command", || pgrep("^sleep 31338$"));
    assert!(
        shmem_kb() >= before + 30_000,
        "overlay upper should hold the 40 MB write"
    );
    runner.kill().expect("SIGKILL");
    runner.wait().expect("wait");
    wait_for("no sandbox process", || {
        !pgrep("^sleep 31338$") && !bwrap_running()
    });
    wait_for("Shmem back to the start value", || {
        shmem_kb() <= before + 1024
    });
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn two_agents_at_once_are_isolated() {
    let dir = repo("two");
    let mut handles = Vec::new();
    for (agent, other) in [("a", "b"), ("b", "a")] {
        let root = dir.0.clone();
        handles.push(thread::spawn(move || {
            let staged = spec(&[("a.txt", &format!("staged-{agent}\n"))]);
            let script = format!(
                "touch marker-{agent}; sleep 1; test ! -e marker-{other}; \
                 cat a.txt > \"$CARGO_TARGET_DIR/seen\""
            );
            sandbox(&root, agent).run(&staged, &sh(&script), &[])
        }));
    }
    for handle in handles {
        assert_eq!(handle.join().expect("thread"), Ok(0));
    }
    assert_eq!(cache_file(&dir.0, "a", "seen"), "staged-a\n");
    assert_eq!(cache_file(&dir.0, "b", "seen"), "staged-b\n");
    assert_eq!(fs::read_to_string(dir.0.join("a.txt")).unwrap(), "A\n");
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn tmp_is_writable_in_the_view_and_gone_afterwards() {
    let dir = repo("tmp");
    let name = format!("tx-e2e-tmp-probe-{}", std::process::id());
    let script = format!("echo hi > /tmp/{name} && test \"$(cat /tmp/{name})\" = hi");
    assert_eq!(
        sandbox(&dir.0, "a").run(&spec(&[]), &sh(&script), &[]),
        Ok(0)
    );
    assert!(!Path::new("/tmp").join(name).exists());
}

#[test]
#[ignore = "run through just run-e2e-linux"]
fn the_home_dir_is_writable_in_the_view_and_unchanged_afterwards() {
    let dir = repo("home");
    let name = format!(".tx-e2e-home-probe-{}", std::process::id());
    let script = format!("mkdir ~/{name} && echo hi > ~/{name}/cache && cat ~/{name}/cache");
    assert_eq!(
        sandbox(&dir.0, "a").run(&spec(&[]), &sh(&script), &[]),
        Ok(0)
    );
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    assert!(!home.join(name).exists());
}

/// I10 on Linux: a second cargo build with unchanged inputs compiles 0 crates.
#[test]
#[ignore = "run through just run-e2e-linux"]
fn second_cargo_build_compiles_nothing() {
    let dir = repo("cargo");
    write_file(
        &dir.0,
        "Cargo.toml",
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(&dir.0, "src/main.rs", "fn main() {}\n");
    let build = "cargo build --offline > \"$CARGO_TARGET_DIR/out$1\" 2>&1";
    for pass in ["1", "2"] {
        let cmd = vec![
            "sh".into(),
            "-c".into(),
            build.into(),
            "sh".into(),
            pass.into(),
        ];
        assert_eq!(sandbox(&dir.0, "a").run(&spec(&[]), &cmd, &[]), Ok(0));
    }
    let first = cache_file(&dir.0, "a", "out1");
    let second = cache_file(&dir.0, "a", "out2");
    assert!(first.contains("Compiling tiny"), "{first}");
    assert!(!second.contains("Compiling"), "{second}");
}
