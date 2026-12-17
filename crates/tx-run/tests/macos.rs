#![cfg(target_os = "macos")]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tx_app::{Command, RunOutcome, Tracked, ViewHost};
use tx_domain::view::{Change, Files, LayerOp, Manifest, plan_layer};
use tx_run::{GitTracked, MacViewHost, Start};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tx-run-{name}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let full = root.join(rel);
    fs::create_dir_all(full.parent().expect("parent")).expect("create dirs");
    fs::write(full, content).expect("write file");
}

/// A Git repository that tracks each of `files`, plus an untracked `.tx`.
fn repo(name: &str, files: &[(&str, &str)]) -> (Temp, PathBuf) {
    let temp = Temp::new(name);
    let root = temp.0.clone();
    for (rel, content) in files {
        write_file(&root, rel, content);
    }
    write_file(&root, ".tx/marker", "state");
    for args in [&["init", "-q"][..], &["add", "-A", "--", ".", ":!.tx"]] {
        let status = Process::new("git").arg("-C").arg(&root).args(args).status();
        assert!(status.expect("run git").success());
    }
    (temp, root)
}

fn host(root: &Path) -> MacViewHost {
    MacViewHost::new(root.to_path_buf(), PathBuf::new())
}

fn tree(root: &Path, agent: &str) -> PathBuf {
    root.join(".tx/views").join(agent).join("tree")
}

fn files(items: &[(&str, &str)]) -> Files {
    let mut wanted = Files::new();
    for (rel, content) in items {
        wanted.insert(PathBuf::from(rel), content.as_bytes().to_vec());
    }
    wanted
}

/// What the use case does before a run (`sync_layer` in tx-app).
fn sync(host: &MacViewHost, agent: &str, wanted: &Files) -> Result<(), String> {
    let found = host.read_manifest(agent)?;
    let known = found.is_some();
    let last = if let Some(manifest) = found {
        manifest
    } else {
        host.reset_layer(agent)?;
        Manifest::default()
    };
    let plan = plan_layer(wanted, &last).map_err(|err| err.to_string())?;
    if known && plan.ops.is_empty() {
        return Ok(());
    }
    host.remove_manifest(agent)?;
    host.apply(agent, &plan.ops)?;
    host.write_manifest(agent, &plan.manifest)
}

fn command(program: &str, args: &[&str]) -> Command {
    Command {
        program: program.to_string(),
        args: args.iter().map(ToString::to_string).collect(),
    }
}

fn shell(script: &str) -> Command {
    command("sh", &["-c", script])
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("read file")
}

#[test]
fn two_agents_see_different_contents_and_the_repo_stays() {
    let (_temp, root) = repo("agents", &[("a.txt", "base\n")]);
    let host = host(&root);
    sync(&host, "one", &files(&[("a.txt", "one\n")])).expect("sync one");
    sync(&host, "two", &files(&[("a.txt", "two\n")])).expect("sync two");
    assert_eq!(read(&tree(&root, "one").join("a.txt")), "one\n");
    assert_eq!(read(&tree(&root, "two").join("a.txt")), "two\n");
    assert_eq!(read(&root.join("a.txt")), "base\n");
}

#[test]
fn reset_rebuilds_the_tree_and_never_copies_dot_tx() {
    let (_temp, root) = repo("reset", &[("a.txt", "base\n"), ("dir/b.txt", "deep\n")]);
    let host = host(&root);
    host.reset_layer("one").expect("first reset");
    write_file(&tree(&root, "one"), "junk.txt", "stale");
    assert_eq!(host.read_manifest("one"), Ok(None));
    host.reset_layer("one").expect("second reset");
    let view = tree(&root, "one");
    assert_eq!(read(&view.join("dir/b.txt")), "deep\n");
    assert!(!view.join("junk.txt").exists());
    assert!(!view.join(".tx").exists());
    assert!(root.join(".tx/marker").exists());
}

#[test]
fn a_run_with_no_change_copies_nothing() {
    let (_temp, root) = repo("nocopy", &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let host = host(&root);
    sync(&host, "one", &Files::new()).expect("sync");
    for _ in 0..2 {
        let outcome = host.run("one", &command("true", &[])).expect("run");
        assert_eq!(outcome, RunOutcome::Exited(0));
    }
    assert_eq!(host.copied(), 0);
    write_file(&root, "a.txt", "changed on disk\n");
    host.run("one", &command("true", &[])).expect("run");
    assert_eq!(host.copied(), 1);
    assert_eq!(read(&tree(&root, "one").join("a.txt")), "changed on disk\n");
}

#[test]
fn resync_follows_the_repo_but_keeps_staged_paths() {
    let (_temp, root) = repo(
        "resync",
        &[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")],
    );
    let host = host(&root);
    sync(&host, "one", &files(&[("a.txt", "staged\n")])).expect("sync");
    write_file(&root, "a.txt", "repo a changed\n");
    write_file(&root, "b.txt", "repo b changed\n");
    fs::remove_file(root.join("c.txt")).expect("remove c");
    host.run("one", &command("true", &[])).expect("run");
    let view = tree(&root, "one");
    assert_eq!(read(&view.join("a.txt")), "staged\n");
    assert_eq!(read(&view.join("b.txt")), "repo b changed\n");
    assert!(!view.join("c.txt").exists());
}

#[test]
fn a_planted_symlink_is_never_followed() {
    let (_temp, root) = repo("plant", &[("dir/a.txt", "a\n")]);
    let outside = Temp::new("outside");
    let host = host(&root);
    sync(&host, "one", &Files::new()).expect("sync");
    let view = tree(&root, "one");
    fs::remove_dir_all(view.join("dir")).expect("remove dir");
    symlink(&outside.0, view.join("dir")).expect("plant symlink");
    let write = LayerOp::Write {
        path: PathBuf::from("dir/new.txt"),
        content: b"escape".to_vec(),
    };
    assert!(host.apply("one", &[write]).is_err());
    let remove = LayerOp::Remove {
        path: PathBuf::from("dir/a.txt"),
    };
    assert!(host.apply("one", &[remove]).is_err());
    assert_eq!(fs::read_dir(&outside.0).expect("list").count(), 0);
}

#[test]
fn changes_report_written_removed_and_symlink_but_not_tx_writes() {
    let (_temp, root) = repo(
        "changes",
        &[
            ("w.txt", "w\n"),
            ("r.txt", "r\n"),
            ("s.txt", "s\n"),
            ("t.txt", "t\n"),
        ],
    );
    let host = host(&root);
    sync(&host, "one", &files(&[("t.txt", "written by tx\n")])).expect("sync");
    assert!(host.changes("one").expect("changes").is_empty());
    let view = tree(&root, "one");
    fs::write(view.join("w.txt"), "the command wrote this\n").expect("write");
    fs::remove_file(view.join("r.txt")).expect("remove");
    fs::remove_file(view.join("s.txt")).expect("remove");
    symlink("/etc/hosts", view.join("s.txt")).expect("symlink");
    let changes = host.changes("one").expect("changes");
    assert_eq!(changes.len(), 3);
    assert_eq!(
        changes[&PathBuf::from("w.txt")],
        Change::Written(b"the command wrote this\n".to_vec())
    );
    assert_eq!(changes[&PathBuf::from("r.txt")], Change::Removed);
    assert_eq!(changes[&PathBuf::from("s.txt")], Change::Symlink);
    let cleared: BTreeSet<PathBuf> = [PathBuf::from("w.txt")].into();
    host.clear("one", &cleared).expect("clear");
    assert!(view.join("w.txt").exists());
    assert_eq!(host.changes("one").expect("changes").len(), 2);
}

#[test]
fn exit_status_maps_to_the_outcome() {
    let (_temp, root) = repo("exit", &[("a.txt", "a\n")]);
    let host = host(&root);
    sync(&host, "one", &Files::new()).expect("sync");
    let run = |command: &Command| host.run("one", command).expect("run");
    assert_eq!(run(&shell("exit 3")), RunOutcome::Exited(3));
    assert_eq!(run(&shell("kill -TERM $$")), RunOutcome::Signaled(15));
    assert_eq!(
        run(&command("no-such-program-tx-run", &[])),
        RunOutcome::NotFound
    );
    let plain = root.join("plain");
    fs::write(&plain, "#!/bin/sh\n").expect("write");
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).expect("chmod");
    let plain = plain.to_str().expect("utf8").to_string();
    assert_eq!(run(&command(&plain, &[])), RunOutcome::NotExecutable);
}

#[test]
fn the_command_runs_in_the_mapped_directory() {
    let (_temp, root) = repo("cwd", &[("sub/a.txt", "a\n")]);
    let host = MacViewHost::new(root.clone(), PathBuf::from("sub"));
    sync(&host, "one", &Files::new()).expect("sync");
    let outcome = host
        .run("one", &shell("echo here > marker.txt"))
        .expect("run");
    assert_eq!(outcome, RunOutcome::Exited(0));
    assert!(tree(&root, "one").join("sub/marker.txt").exists());
    assert!(!root.join("sub/marker.txt").exists());
}

fn group_alive(group: u32) -> bool {
    let status = Process::new("kill")
        .args(["-0", "--", &format!("-{group}")])
        .stderr(std::process::Stdio::null())
        .status();
    status.expect("run kill").success()
}

#[test]
fn the_watchdog_kills_the_group_when_tx_dies() {
    let (_temp, root) = repo("watchdog", &[("a.txt", "a\n")]);
    let host = host(&root);
    sync(&host, "one", &Files::new()).expect("sync");
    let started = host.start("one", &shell("sleep 60 & wait")).expect("start");
    let Start::Running(mut running) = started else {
        panic!("the command did not start");
    };
    let group = running.group();
    assert!(group_alive(group));
    running.simulate_tx_death();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut outcome = None;
    while outcome.is_none() && Instant::now() < deadline {
        outcome = running.try_wait().expect("wait");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(outcome, Some(RunOutcome::Signaled(9)));
    while group_alive(group) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!group_alive(group));
}

#[test]
fn an_invalid_agent_name_is_refused() {
    let (_temp, root) = repo("agent", &[("a.txt", "a\n")]);
    let host = host(&root);
    for name in ["", "..", "a/b", "."] {
        assert!(host.lock(name).is_err(), "{name:?}");
        assert!(host.reset_layer(name).is_err(), "{name:?}");
    }
}

#[test]
fn git_tracked_lists_files_and_fails_outside_a_repo() {
    let (_temp, root) = repo("git", &[("a.txt", "a\n"), ("dir/b.txt", "b\n")]);
    write_file(&root, "untracked.txt", "u");
    let tracked = GitTracked::new(root).tracked().expect("tracked");
    let expected: BTreeSet<PathBuf> = ["a.txt", "dir/b.txt"].map(PathBuf::from).into();
    assert_eq!(tracked, expected);
    let bare = Temp::new("nogit");
    let message = GitTracked::new(bare.0.clone())
        .tracked()
        .expect_err("not a repo");
    assert!(message.contains("needs a git repository"), "{message}");
}
