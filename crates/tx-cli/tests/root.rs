//! Workspace root resolution and `tx init`.
//!
//! Every command runs with a temp HOME, so no test reads or writes the
//! real `~/.cache/tx`.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A temp folder that holds a fake HOME and the workspaces of one test.
struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tx-root-{name}-{}-{seq}", std::process::id()));
        fs::create_dir_all(dir.join("home")).expect("create sandbox");
        let dir = fs::canonicalize(dir).expect("canonical sandbox");
        Self { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    /// Create the folder `rel` and return its path.
    fn mkdir(&self, rel: &str) -> PathBuf {
        let path = self.dir.join(rel);
        fs::create_dir_all(&path).expect("create folder");
        path
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.dir.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        fs::write(path, content).expect("write file");
    }

    /// Run tx in `cwd` with no root from the calling shell.
    fn tx(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin_data: Option<&str>,
        envs: &[(&str, &str)],
    ) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tx"));
        cmd.args(args)
            .current_dir(cwd)
            .env("HOME", self.home())
            .env_remove("TX_ROOT")
            .env_remove("TX_AGENT")
            .env_remove("TX_ENFORCE")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("XDG_RUNTIME_DIR");
        for (key, val) in envs {
            cmd.env(key, val);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd.spawn().expect("spawn tx");
        if let Some(payload) = stdin_data
            && let Some(mut child_in) = child.stdin.take()
        {
            child_in.write_all(payload.as_bytes()).expect("write stdin");
        }
        child.wait_with_output().expect("wait for tx")
    }

    /// Stdout of a command in `cwd` that must exit 0.
    fn ok(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.tx(cwd, args, None, &[]);
        assert_eq!(out.status.code(), Some(0), "tx {args:?}: {}", both(&out));
        stdout(&out)
    }

    fn init(&self, dir: &Path) {
        self.ok(dir, &["init"]);
    }

    /// The root that `tx status` reports from `cwd`.
    fn status_root(&self, cwd: &Path) -> String {
        let status = self.ok(cwd, &["status"]);
        let first = status.lines().next().unwrap_or_default();
        let rest = first
            .strip_prefix("root: ")
            .expect("status starts with the root");
        rest.split("  ").next().unwrap_or_default().to_string()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn both(out: &Output) -> String {
    format!("{}{}", stdout(out), String::from_utf8_lossy(&out.stderr))
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

fn replace_two(file: &str) -> String {
    format!(
        "replace\n  file\n    | {file}\n  target\n    | lines 2..2\n  first\n    | two\n  last\n    | two\n  with\n    | TWO\nend\n"
    )
}

#[test]
fn init_creates_the_state_folder_and_a_second_init_refuses() {
    let sandbox = Sandbox::new("init");
    let root = sandbox.mkdir("ws");
    let out = sandbox.tx(&root, &["init"], None, &[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert!(root.join(".tx/state.db").is_file());
    assert_eq!(
        fs::read_to_string(root.join(".tx/.gitignore")).expect("gitignore"),
        "*\n"
    );

    let again = sandbox.tx(&root, &["init"], None, &[]);
    assert_eq!(again.status.code(), Some(2), "{}", both(&again));
    assert!(both(&again).contains("already"), "{}", both(&again));
}

#[test]
fn a_subdirectory_finds_the_parent_root() {
    let sandbox = Sandbox::new("subdir");
    let root = sandbox.mkdir("ws");
    sandbox.init(&root);
    sandbox.write("ws/a.txt", "one\ntwo\n");
    let deep = sandbox.mkdir("ws/src/deep");

    assert_eq!(sandbox.status_root(&deep), text(&root));
    assert_eq!(
        sandbox.ok(&deep, &["peek", "a.txt", "1..1"]),
        "a.txt@v1  1..1 (1/2 lines)\n1|one\n"
    );
}

#[test]
fn the_nearest_tx_folder_wins() {
    let sandbox = Sandbox::new("nested");
    let outer = sandbox.mkdir("ws");
    let inner = sandbox.mkdir("ws/inner");
    sandbox.init(&outer);
    sandbox.init(&inner);
    let below = sandbox.mkdir("ws/inner/below");

    assert_eq!(sandbox.status_root(&below), text(&inner));
    assert_eq!(sandbox.status_root(&outer), text(&outer));
}

#[test]
fn a_symlinked_or_wrong_case_path_resolves_to_one_root() {
    let sandbox = Sandbox::new("links");
    let root = sandbox.mkdir("Work");
    sandbox.init(&root);
    sandbox.mkdir("Work/sub");
    let link = sandbox.dir.join("link");
    std::os::unix::fs::symlink(&root, &link).expect("symlink");

    assert_eq!(sandbox.status_root(&link.join("sub")), text(&root));
    let wrong_case = sandbox.dir.join("work").join("sub");
    // Only a case-insensitive file system has this path.
    if wrong_case.exists() {
        assert_eq!(sandbox.status_root(&wrong_case), text(&root));
    }
}

#[test]
fn outside_a_workspace_every_command_exits_2_with_a_hint() {
    let sandbox = Sandbox::new("outside");
    let bare = sandbox.mkdir("bare");
    sandbox.write("bare/a.txt", "one\n");
    let bare_text = text(&bare);
    let cases: [&[&str]; 3] = [
        &["status"],
        &["peek", "a.txt"],
        &["--root", &bare_text, "log"],
    ];
    for args in cases {
        let out = sandbox.tx(&bare, args, None, &[]);
        assert_eq!(out.status.code(), Some(2), "tx {args:?}: {}", both(&out));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("tx init"), "{stderr}");
        assert!(stderr.contains("TX_ROOT"), "{stderr}");
    }
    assert!(!bare.join(".tx").exists());
}

#[test]
fn tx_root_overrides_the_current_directory() {
    let sandbox = Sandbox::new("env-root");
    let here = sandbox.mkdir("here");
    let there = sandbox.mkdir("there");
    sandbox.init(&here);
    sandbox.init(&there);
    let there_text = text(&there);

    let out = sandbox.tx(&here, &["status"], None, &[("TX_ROOT", &there_text)]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert!(
        stdout(&out).starts_with(&format!("root: {there_text}  ")),
        "{}",
        both(&out)
    );
}

#[test]
fn init_imports_the_cache_database_and_keeps_staged_work() {
    let sandbox = Sandbox::new("import");
    let source = sandbox.mkdir("source");
    sandbox.init(&source);
    sandbox.write("source/a.txt", "one\ntwo\n");
    let staged = sandbox.tx(&source, &["exec"], Some(&replace_two("a.txt@v1")), &[]);
    assert_eq!(staged.status.code(), Some(0), "{}", both(&staged));

    // The old layout kept the state of a folder in ~/.cache/tx/<hash>.db.
    let target = sandbox.mkdir("target");
    sandbox.write("target/a.txt", "one\ntwo\n");
    let hash = tx_domain::buffer::sha256_hex(text(&target).as_bytes());
    let cache = sandbox.home().join(".cache/tx");
    fs::create_dir_all(&cache).expect("create cache");
    let legacy = cache.join(format!("{}.db", &hash[..16]));
    fs::copy(source.join(".tx/state.db"), &legacy).expect("copy state");

    let out = sandbox.tx(&target, &["init"], None, &[]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert!(stdout(&out).contains(&text(&legacy)), "{}", both(&out));
    assert!(legacy.exists(), "init copies, it does not move");
    let status = sandbox.ok(&target, &["status"]);
    assert!(status.contains("M a.txt@v2"), "{status}");
    sandbox.ok(&target, &["commit"]);
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("read"),
        "one\nTWO\n"
    );
}

#[test]
fn hook_and_cli_resolve_the_same_root_from_a_subdirectory() {
    let sandbox = Sandbox::new("hook-root");
    let root = sandbox.mkdir("ws");
    sandbox.init(&root);
    sandbox.write("ws/a.txt", "one\ntwo\n");
    let sub = sandbox.mkdir("ws/sub");

    let staged = sandbox.tx(&sub, &["exec"], Some(&replace_two("a.txt@v1")), &[]);
    assert_eq!(staged.status.code(), Some(0), "{}", both(&staged));
    let payload = serde_json::json!({
        "hook_event_name": "Stop",
        "cwd": text(&sub),
        "session_id": "s1",
    })
    .to_string();
    let stop = sandbox.tx(&sub, &["hook"], Some(&payload), &[]);
    assert_eq!(stop.status.code(), Some(0), "{}", both(&stop));
    assert!(stdout(&stop).contains("a.txt"), "{}", both(&stop));
}

#[test]
fn a_tx_workspace_writes_nothing_under_the_cache() {
    let sandbox = Sandbox::new("no-cache");
    let root = sandbox.mkdir("ws");
    sandbox.init(&root);
    sandbox.write("ws/a.txt", "one\ntwo\n");
    let session = |event: &str| {
        serde_json::json!({ "hook_event_name": event, "cwd": text(&root), "session_id": "s1" })
            .to_string()
    };
    sandbox.ok(&root, &["peek", "a.txt", "1..2"]);
    let staged = sandbox.tx(&root, &["exec"], Some(&replace_two("a.txt@v1")), &[]);
    assert_eq!(staged.status.code(), Some(0), "{}", both(&staged));
    for args in [
        &["status"][..],
        &["log"],
        &["diff"],
        &["status", "--qf"],
        &["commit"],
    ] {
        sandbox.ok(&root, args);
    }
    for event in ["SessionStart", "Stop"] {
        let out = sandbox.tx(&root, &["hook"], Some(&session(event)), &[]);
        assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    }

    assert!(
        root.join(".tx/session-s1").is_file(),
        "the session mark lives in .tx/"
    );
    let cache = sandbox.home().join(".cache/tx");
    let entries: Vec<_> = fs::read_dir(&cache)
        .map_or_default(|dir| dir.flatten().map(|entry| entry.path()).collect());
    assert!(entries.is_empty(), "files under the cache: {entries:?}");
}

#[test]
fn find_skips_the_state_folder() {
    let sandbox = Sandbox::new("find");
    let root = sandbox.mkdir("ws");
    sandbox.init(&root);
    sandbox.write("ws/a.txt", "*\n");
    assert_eq!(sandbox.ok(&root, &["find", "\\*"]), "a.txt@v1\n1:*\n");
}
