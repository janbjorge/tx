//! End to end tests of the macOS backend: a real git repository, a real
//! `mount_nfs` mount, a real cargo build. Run with `just run-e2e`.
#![cfg(target_os = "macos")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tx_app::{HIDDEN_NAMES, Sandbox};
use tx_domain::view::ViewSpec;
use tx_sandbox::macos::MacosSandbox;

struct Repo {
    base: PathBuf,
    root: PathBuf,
    out: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        // A leftover mount must stay: removing through it would hang.
        if mounts_under(&self.root).is_empty() {
            let _ = fs::remove_dir_all(&self.base);
        }
    }
}

fn run_ok(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn repo(name: &str) -> Repo {
    let base = std::env::temp_dir().join(format!("tx-e2e-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("repo");
    let out = base.join("out");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&out).unwrap();
    let base = fs::canonicalize(&base).unwrap();
    let (root, out) = (base.join("repo"), base.join("out"));
    put(
        &root.join("Cargo.toml"),
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    put(
        &root.join("src/main.rs"),
        "fn main() { println!(\"hi\"); }\n",
    );
    put(&root.join("README.md"), "readme v1\n");
    put(&root.join("docs/guide.md"), "guide\n");
    put(&root.join(".gitignore"), "target/\n.tx/\n");
    std::os::unix::fs::symlink("README.md", root.join("readme-link")).unwrap();
    run_ok(&root, "git", &["init", "-q", "-b", "main"]);
    run_ok(&root, "cargo", &["generate-lockfile", "--offline"]);
    run_ok(&root, "git", &["add", "-A"]);
    run_ok(
        &root,
        "git",
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );
    put(&root.join("scratch.txt"), "untracked\n");
    put(&root.join("target/junk"), "build output\n");
    put(&root.join(".tx/marker"), "state\n");
    // Refresh the index now, so the snapshots below see no later change.
    run_ok(&root, "git", &["status", "--porcelain"]);
    Repo { base, root, out }
}

fn spec(files: &[(&str, &str)]) -> ViewSpec {
    let files = files
        .iter()
        .map(|(path, text)| (PathBuf::from(path), text.as_bytes().to_vec()))
        .collect();
    let hidden = HIDDEN_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    ViewSpec::new(files, Vec::new(), hidden).unwrap()
}

fn command(script: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

fn run_view(repo: &Repo, agent: &str, view: &ViewSpec, script: &str) -> Result<i32, String> {
    MacosSandbox::new(&repo.root, agent, &repo.root).run(view, &command(script), &[])
}

fn mounts_under(root: &Path) -> Vec<String> {
    let listing = Command::new("/sbin/mount").output().unwrap();
    let needle = root.display().to_string();
    String::from_utf8_lossy(&listing.stdout)
        .lines()
        .filter(|line| line.contains(&needle))
        .map(str::to_string)
        .collect()
}

/// Metadata and content of every entry on disk, except .tx.
fn snapshot(root: &Path) -> String {
    let script = "find . -path ./.tx -prune -o -exec stat -f '%N %p %z %Fm' {} + | sort; \
                  find . -path ./.tx -prune -o -type f -exec shasum {} + | sort";
    run_ok(root, "sh", &["-c", script])
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn wait_for(path: &Path, seconds: u64) {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !path.exists() {
        assert!(
            Instant::now() < end,
            "timeout waiting for {}",
            path.display()
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn the_pwd_variable_names_the_view_not_the_repository() {
    let repo = repo("pwd");
    let out = repo.out.join("pwd.txt");
    let program = format!("BEGIN {{ print ENVIRON[\"PWD\"] > \"{}\" }}", out.display());
    let cmd = ["/usr/bin/awk".to_string(), program];
    let env = [("PWD".to_string(), repo.root.display().to_string())];
    let sandbox = MacosSandbox::new(&repo.root, "pwd", &repo.root);
    assert_eq!(sandbox.run(&spec(&[]), &cmd, &env).unwrap(), 0);
    assert!(read(&out).contains("/.tx/run/pwd/view"), "{}", read(&out));
}

const STAGED: [(&str, &str); 3] = [
    ("README.md", "staged readme\n"),
    ("docs/new.md", "new file\n"),
    ("fresh/dir/x.txt", "deep\n"),
];

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn the_view_is_disk_plus_the_staged_files_and_disk_does_not_change() {
    let repo = repo("tree");
    let before = snapshot(&repo.root);
    let out = repo.out.display();
    let lower = "Cargo.toml src/main.rs docs/guide.md readme-link .gitignore scratch.txt src";
    let stat = "stat -f '%N %p %z %u %g %Fm %HT'";
    let script = format!(
        "tar cf {out}/view.tar . && {stat} {lower} > {out}/view-stat.txt && \
         git status --porcelain > {out}/view-status.txt && \
         ls -a > {out}/view-ls.txt"
    );
    let code = run_view(&repo, "tree", &spec(&STAGED), &script).unwrap();
    assert_eq!(code, 0);
    // I2: the tree of the view equals a copy of the disk plus the staged files.
    let (got, want) = (repo.base.join("got"), repo.base.join("want"));
    fs::create_dir_all(&got).unwrap();
    run_ok(
        &repo.base,
        "tar",
        &[
            "xf",
            &format!("{out}/view.tar"),
            "-C",
            got.to_str().unwrap(),
        ],
    );
    run_ok(
        &repo.base,
        "cp",
        &["-R", repo.root.to_str().unwrap(), want.to_str().unwrap()],
    );
    run_ok(&want, "rm", &["-rf", "target", ".tx"]);
    for (path, text) in STAGED {
        put(&want.join(path), text);
    }
    run_ok(&repo.base, "diff", &["-r", "got", "want"]);
    let listing = read(&repo.out.join("view-ls.txt"));
    assert!(
        !listing
            .lines()
            .any(|name| name == "target" || name == ".tx"),
        "{listing}"
    );
    // I5: attributes of lower files equal lstat on disk.
    let disk = run_ok(&repo.root, "sh", &["-c", &format!("{stat} {lower}")]);
    assert_eq!(read(&repo.out.join("view-stat.txt")), disk);
    // git status in the view is the disk status plus the staged files.
    let status = read(&repo.out.join("view-status.txt"));
    assert_eq!(
        status,
        " M README.md\n?? docs/new.md\n?? fresh/\n?? scratch.txt\n"
    );
    // I1: the disk is the same.
    assert_eq!(snapshot(&repo.root), before);
    assert_eq!(mounts_under(&repo.root), Vec::<String>::new());
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn writes_in_the_view_never_reach_the_disk() {
    let repo = repo("writes");
    let before = snapshot(&repo.root);
    let out = repo.out.display();
    let script = format!(
        "echo new > created.txt && echo more >> Cargo.toml && rm src/main.rs && \
         mkdir made && echo x > made/y && \
         cat created.txt > {out}/created.txt && ! test -e src/main.rs && test -e made/y"
    );
    assert_eq!(run_view(&repo, "writes", &spec(&[]), &script).unwrap(), 0);
    assert_eq!(read(&repo.out.join("created.txt")), "new\n");
    assert_eq!(snapshot(&repo.root), before);
    assert!(!repo.root.join("created.txt").exists());
    assert!(!repo.root.join("made").exists());
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn an_absolute_path_reads_no_stale_text_and_writes_nothing_on_disk() {
    let repo = repo("absolute");
    let before = snapshot(&repo.root);
    let files = vec![(PathBuf::from("README.md"), b"staged\n".to_vec())];
    let view = ViewSpec::new(files, vec!["docs/guide.md".into()], Vec::new()).unwrap();
    let root = repo.root.display();
    let script = format!(
        "cat {root}/Cargo.toml && ! cat {root}/README.md && ! cat {root}/docs/guide.md && \
         ! touch {root}/leak && ! rm -f {root}/Cargo.toml && \
         test \"$(cat \"$PWD/README.md\")\" = staged && touch \"$PWD/made\" && \
         mkdir -p \"$CARGO_TARGET_DIR\""
    );
    assert_eq!(run_view(&repo, "absolute", &view, &script), Ok(0));
    assert_eq!(snapshot(&repo.root), before);
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn a_file_keeps_its_extended_attributes_when_it_is_copied_into_the_view() {
    let repo = repo("xattr");
    let tagged = repo.out.join("tagged.txt");
    put(&tagged, "text\n");
    run_ok(
        &repo.out,
        "xattr",
        &["-w", "user.demo", "kept", "tagged.txt"],
    );
    let script = format!(
        "cp {} docs && test \"$(xattr -p user.demo docs/tagged.txt)\" = kept && \
         test \"$(ls -A docs | xargs)\" = 'guide.md tagged.txt' && rm -r docs && ! test -e docs",
        tagged.display()
    );
    assert_eq!(run_view(&repo, "xattr", &spec(&[]), &script), Ok(0));
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn a_removed_file_is_absent_in_the_view_only() {
    let repo = repo("removed");
    let view = |removed: &[&str]| {
        let removed = removed.iter().map(PathBuf::from).collect();
        ViewSpec::new(Vec::new(), removed, Vec::new()).unwrap()
    };
    let gone = view(&["docs/guide.md"]);
    let script = "! test -e docs/guide.md && test -z \"$(ls docs)\" && \
                  git status --porcelain docs | grep -q '^ D docs/guide.md$'";
    // The second run reads the mtime record that the first one wrote.
    for _ in 0..2 {
        assert_eq!(run_view(&repo, "removed", &gone, script), Ok(0));
    }
    let back = run_view(&repo, "removed", &view(&[]), "test -e docs/guide.md");
    assert_eq!(back, Ok(0));
    assert_eq!(read(&repo.root.join("docs/guide.md")), "guide\n");
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn a_renamed_script_stays_executable() {
    let repo = repo("renamed");
    let files = vec![(PathBuf::from("bin/new.sh"), b"#!/bin/sh\nexit 7\n".to_vec())];
    let view = ViewSpec::new(files, vec!["docs/guide.md".into()], Vec::new()).unwrap();
    let view = view.with_modes([(PathBuf::from("bin/new.sh"), 0o755)].into());
    let script = "! test -e docs/guide.md && bin/new.sh";
    assert_eq!(run_view(&repo, "renamed", &view, script), Ok(7));
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn the_exit_code_passes_through() {
    let repo = repo("exit");
    assert_eq!(run_view(&repo, "exit", &spec(&[]), "exit 7").unwrap(), 7);
    assert_eq!(run_view(&repo, "exit", &spec(&[]), "exit 0").unwrap(), 0);
    let missing = ["tx-no-such-program".to_string()];
    let sandbox = MacosSandbox::new(&repo.root, "exit", &repo.root);
    assert_eq!(sandbox.run(&spec(&[]), &missing, &[]), Ok(127));
    assert_eq!(mounts_under(&repo.root), Vec::<String>::new());
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn the_cache_dir_is_the_default_target_dir_unless_the_caller_sets_one() {
    let repo = repo("env");
    let out = repo.out.display();
    let script = format!("echo \"$CARGO_TARGET_DIR\" > {out}/target.txt");
    run_view(&repo, "env", &spec(&[]), &script).unwrap();
    let want = std::env::var("CARGO_TARGET_DIR")
        .unwrap_or_else(|_| repo.root.join(".tx/cache/env/target").display().to_string());
    assert_eq!(read(&repo.out.join("target.txt")).trim(), want);
    let own = ("CARGO_TARGET_DIR".to_string(), "/chosen".to_string());
    let sandbox = MacosSandbox::new(&repo.root, "env", &repo.root);
    sandbox.run(&spec(&[]), &command(&script), &[own]).unwrap();
    assert_eq!(read(&repo.out.join("target.txt")).trim(), "/chosen");
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn two_agents_at_once_see_only_their_own_files() {
    let repo = repo("two");
    let out = repo.out.display().to_string();
    let mut workers = Vec::new();
    for (agent, other) in [("a", "b"), ("b", "a")] {
        let (root, out) = (repo.root.clone(), out.clone());
        workers.push(thread::spawn(move || {
            let text = format!("staged by {agent}\n");
            let files = [("README.md", text.as_str())];
            let script = format!(
                "touch mark_{agent} && touch {out}/marked_{agent} && \
                 i=0; while [ ! -e {out}/marked_{other} ] && [ $i -lt 200 ]; do sleep 0.1; i=$((i+1)); done; \
                 cat README.md > {out}/readme_{agent}; ls > {out}/ls_{agent}"
            );
            let sandbox = MacosSandbox::new(&root, agent, &root);
            sandbox.run(&spec(&files), &command(&script), &[]).unwrap()
        }));
    }
    for worker in workers {
        assert_eq!(worker.join().unwrap(), 0);
    }
    for (agent, other) in [("a", "b"), ("b", "a")] {
        assert_eq!(
            read(&repo.out.join(format!("readme_{agent}"))),
            format!("staged by {agent}\n")
        );
        let listing = read(&repo.out.join(format!("ls_{agent}")));
        assert!(
            listing.lines().any(|name| name == format!("mark_{agent}")),
            "{listing}"
        );
        assert!(
            !listing.lines().any(|name| name == format!("mark_{other}")),
            "{listing}"
        );
    }
    assert!(!repo.root.join("mark_a").exists());
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn a_second_run_of_the_same_agent_is_refused_at_once() {
    let repo = repo("lock");
    let started = repo.out.join("started");
    let root = repo.root.clone();
    let script = format!("touch {}; sleep 3", started.display());
    let first = thread::spawn(move || {
        MacosSandbox::new(&root, "same", &root)
            .run(&spec(&[]), &command(&script), &[])
            .unwrap()
    });
    wait_for(&started, 20);
    let begun = Instant::now();
    let error = run_view(&repo, "same", &spec(&[]), "true").unwrap_err();
    assert!(error.contains("already has a run in progress"), "{error}");
    assert!(begun.elapsed() < Duration::from_secs(2));
    assert_eq!(first.join().unwrap(), 0);
}

#[test]
#[ignore = "mounts an NFS view and runs cargo: run through just run-e2e"]
fn a_second_build_with_unchanged_inputs_compiles_nothing() {
    let repo = repo("cargo");
    let out = repo.out.display();
    for round in ["1", "2"] {
        let script = format!("cargo build > {out}/build{round}.txt 2>&1");
        assert_eq!(
            run_view(&repo, "builder", &spec(&[]), &script).unwrap(),
            0,
            "round {round}"
        );
    }
    let count = |round: &str| {
        let text = read(&repo.out.join(format!("build{round}.txt")));
        text.lines()
            .filter(|line| line.contains("Compiling"))
            .count()
    };
    assert!(count("1") >= 1);
    assert_eq!(count("2"), 0, "{}", read(&repo.out.join("build2.txt")));
}

/// The runner is this test binary again, so the test can signal it.
#[test]
#[ignore = "helper of the signal tests"]
fn helper_runner() {
    let (Ok(root), Ok(script)) = (std::env::var("TX_E2E_ROOT"), std::env::var("TX_E2E_SCRIPT"))
    else {
        return;
    };
    let sandbox = MacosSandbox::new(&root, "runner", &root);
    let code = sandbox
        .run(&spec(&[]), &command(&script), &[])
        .unwrap_or(99);
    std::process::exit(code);
}

fn spawn_runner(repo: &Repo) -> (std::process::Child, PathBuf) {
    let pid_file = repo.out.join("sleep.pid");
    let script = format!("echo $$ > {}; exec sleep 120", pid_file.display());
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["helper_runner", "--exact", "--ignored", "--test-threads=1"])
        .env("TX_E2E_ROOT", &repo.root)
        .env("TX_E2E_SCRIPT", script)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&pid_file, 30);
    thread::sleep(Duration::from_millis(200));
    (child, pid_file)
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn sigint_stops_the_command_with_130_and_leaves_no_mount() {
    let repo = repo("sigint");
    let (mut runner, pid_file) = spawn_runner(&repo);
    assert_eq!(mounts_under(&repo.root).len(), 1);
    let begun = Instant::now();
    run_ok(&repo.root, "kill", &["-INT", &runner.id().to_string()]);
    let status = runner.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    assert!(begun.elapsed() < Duration::from_secs(10));
    assert_eq!(mounts_under(&repo.root), Vec::<String>::new());
    assert!(!alive(&read(&pid_file)));
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn sigkill_of_the_runner_ends_the_command_and_drops_the_mount() {
    let repo = repo("sigkill");
    let (mut runner, pid_file) = spawn_runner(&repo);
    assert_eq!(mounts_under(&repo.root).len(), 1);
    let begun = Instant::now();
    runner.kill().unwrap();
    runner.wait().unwrap();
    // The runner holds the server: its death is the end of the server.
    while !mounts_under(&repo.root).is_empty() {
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "mount still there"
        );
        thread::sleep(Duration::from_millis(200));
    }
    assert!(!alive(&read(&pid_file)));
}

#[test]
#[ignore = "mounts an NFS view: run through just run-e2e"]
fn the_next_run_sweeps_the_stale_mount_of_a_killed_runner() {
    let repo = repo("sweep");
    let (mut runner, _) = spawn_runner(&repo);
    runner.kill().unwrap();
    runner.wait().unwrap();
    // Before macOS drops the dead mount by itself: the sweep must do it.
    let begun = Instant::now();
    let code = MacosSandbox::new(&repo.root, "runner", &repo.root)
        .run(&spec(&[]), &command("true"), &[])
        .unwrap();
    assert_eq!(code, 0);
    assert!(
        begun.elapsed() < Duration::from_secs(4),
        "the run waited for macOS to drop the stale mount"
    );
    assert_eq!(mounts_under(&repo.root), Vec::<String>::new());
}
