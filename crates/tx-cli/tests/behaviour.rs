//! Black-box tests that pin what the `tx` binary does today.
//!
//! Each test drives `target/debug/tx` through a temp workspace and checks
//! exit codes, output text, and files on disk. They must keep passing when
//! the storage or process model under the CLI changes.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tx-behaviour-{name}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp repo");
        let init = run_tx(&dir, "", &["init"], None);
        assert_eq!(init.status.code(), Some(0), "tx init: {}", text(&init));
        Self { dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.dir.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(full, content).expect("write file");
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).expect("read file")
    }

    fn run(&self, agent: &str, args: &[&str], stdin_data: Option<&str>) -> Output {
        run_tx(&self.dir, agent, args, stdin_data)
    }

    fn exec(&self, agent: &str, program: &str) -> Output {
        self.run(agent, &["exec"], Some(program))
    }

    /// Stdout of a command that must exit 0.
    fn ok(&self, agent: &str, args: &[&str]) -> String {
        let out = self.run(agent, args, None);
        assert_eq!(out.status.code(), Some(0), "tx {args:?}: {}", text(&out));
        text(&out)
    }

    /// The canonical root as `tx status` prints it.
    fn root_text(&self) -> String {
        fs::canonicalize(&self.dir)
            .expect("canonical root")
            .display()
            .to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn run_tx(root: &std::path::Path, agent: &str, args: &[&str], stdin_data: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tx"));
    cmd.arg("--root").arg(root);
    if !agent.is_empty() {
        cmd.arg("--agent").arg(agent);
    }
    cmd.args(args);
    // Values from the calling shell would change the root or whose edits a test sees.
    cmd.env_remove("TX_ROOT")
        .env_remove("TX_AGENT")
        .env_remove("TX_ENFORCE")
        .env_remove("CLAUDE_CODE_SESSION_ID");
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

/// The text with each UTC time, as in `2026-12-20T10:29:55Z`, written as `<time>`.
fn masked(text: &str) -> String {
    let words: Vec<&str> = text
        .split(' ')
        .map(|word| {
            let stamp = word.len() == 20 && word.as_bytes()[10] == b'T' && word.ends_with('Z');
            if stamp { "<time>" } else { word }
        })
        .collect();
    words.join(" ")
}

/// The reply: stdout for exit 0 and 1, stderr for an error, exit 2 and up.
fn text(out: &Output) -> String {
    let error = out.status.code().is_some_and(|code| code >= 2);
    String::from_utf8_lossy(if error { &out.stderr } else { &out.stdout }).into_owned()
}

/// A `replace` of one line with one or more new lines.
fn replace_line(file: &str, old: &str, new_lines: &[&str]) -> String {
    let new = new_lines.join("\n");
    format!(
        "replace(\n    file=\"{file}\",\n    old=r\"\"\"\n{old}\n\"\"\",\n    new=r\"\"\"\n{new}\n\"\"\",\n)\n"
    )
}

/// A `delete` of a span. It does not quote its middle, so tx checks it
/// against the last read of the actor.
fn delete_span(file: &str, start: &str, end: &str) -> String {
    format!(
        "delete(\n    file=\"{file}\",\n    start=r\"\"\"\n{start}\n\"\"\",\n    end=r\"\"\"\n{end}\n\"\"\",\n)\n"
    )
}

fn append_x(file: &str) -> String {
    format!("insert(\n    file=\"{file}\",\n    at=\"bottom\",\n    new=r\"\"\"\nx\n\"\"\",\n)\n")
}

const NOTHING_STAGED_TAIL: &str = "error: program rejected with 1 error; nothing staged\n";

#[test]
fn exec_stages_without_touching_disk_and_commit_writes_disk() {
    let repo = Repo::new("stage-commit");
    repo.write("notes.txt", "one\ntwo\nthree\n");

    let staged = repo.exec("alice", &replace_line("notes.txt", "two", &["TWO"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));
    assert_eq!(
        text(&staged),
        "OK tx#1 line 1: replace notes.txt@v2 2-2 (+1 -1)\n1|one\n2|TWO\n3|three\n"
    );
    assert_eq!(repo.read("notes.txt"), "one\ntwo\nthree\n");

    assert_eq!(
        repo.ok("alice", &["commit"]),
        "COMMITTED 1 files: notes.txt\n"
    );
    assert_eq!(repo.read("notes.txt"), "one\nTWO\nthree\n");
    assert_eq!(repo.ok("alice", &["commit"]), "nothing to commit\n");
}

#[test]
fn staged_edits_survive_across_processes() {
    let repo = Repo::new("survive");
    repo.write("notes.txt", "one\ntwo\nthree\n");
    let staged = repo.exec("alice", &replace_line("notes.txt", "two", &["TWO"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));

    let expected_status = format!(
        "root: {}  open: 1  dirty: 1  staged_tx: 1\n  M notes.txt@v2\n",
        repo.root_text()
    );
    assert_eq!(repo.ok("bob", &["status"]), expected_status);
    assert_eq!(
        repo.ok("bob", &["peek", "notes.txt:1-3"]),
        "notes.txt@v2  1-3 (3/3 lines)\n1|one\n2|TWO\n3|three\n"
    );

    assert_eq!(repo.read("notes.txt"), "one\ntwo\nthree\n");
    // The version read by an earlier process is still valid for a new edit.
    let next = repo.exec("alice", &replace_line("notes.txt", "three", &["THREE"]));
    assert_eq!(next.status.code(), Some(0), "{}", text(&next));
    assert_eq!(
        repo.ok("alice", &["commit"]),
        "COMMITTED 1 files: notes.txt\n"
    );
    assert_eq!(repo.read("notes.txt"), "one\nTWO\nTHREE\n");
}

#[test]
fn two_actors_on_separate_spans_both_apply_and_line_numbers_rebase() {
    let repo = Repo::new("rebase");
    repo.write("notes.txt", "line1\nline2\nline3\nline4\nline5\n");

    let first = repo.exec(
        "bot-a",
        &replace_line("notes.txt", "line1", &["LINE1", "EXTRA"]),
    );
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    // bot-b read v1; its line 5 is line 6 after bot-a's extra line.
    let second = repo.exec("bot-b", &replace_line("notes.txt", "line5", &["LINE5"]));
    assert_eq!(second.status.code(), Some(0), "{}", text(&second));
    assert_eq!(
        text(&second),
        "OK tx#2 line 1: replace notes.txt@v3 6-6 (+1 -1)\n5|line4\n6|LINE5\n"
    );

    assert_eq!(
        repo.ok("bot-a", &["commit", "--all"]),
        "COMMITTED 1 files: notes.txt\n"
    );
    assert_eq!(
        repo.read("notes.txt"),
        "LINE1\nEXTRA\nline2\nline3\nline4\nLINE5\n"
    );
}

#[test]
fn overlapping_edit_without_a_new_read_conflicts_with_exit_4_and_stages_nothing() {
    let repo = Repo::new("overlap");
    repo.write("notes.txt", "one\ntwo\nthree\n");
    let first = repo.exec("alice", &replace_line("notes.txt", "two", &["TWO"]));
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));

    // The quoted line is no longer in the buffer, so the program fails.
    let gone = repo.exec("bob", &replace_line("notes.txt", "two", &["CLASH"]));
    assert_eq!(gone.status.code(), Some(3), "{}", text(&gone));

    // A span does not quote its middle: an overlap is a conflict, exit 4.
    let clash = repo.exec("bob", &delete_span("notes.txt", "one", "three"));
    assert_eq!(clash.status.code(), Some(4), "{}", text(&clash));
    let clash_text = text(&clash);
    assert!(
        clash_text.starts_with(
            "error: CONFLICT notes.txt@v2 (tx#1 alice): overlapping edit at 2-2 conflicts with 1-3"
        ),
        "{clash_text}"
    );
    assert!(clash_text.ends_with(NOTHING_STAGED_TAIL), "{clash_text}");

    assert_eq!(
        masked(&repo.ok("bob", &["log"])),
        "#1 [staged] <time> alice (+1 -1) notes.txt - \n"
    );
    assert_eq!(
        repo.ok("bob", &["peek", "notes.txt:2-2"]),
        "notes.txt@v2  2-2 (1/3 lines)\n2|TWO\n"
    );
}

#[test]
fn external_write_under_a_dirty_buffer_is_stale_with_exit_4_and_stages_nothing() {
    let repo = Repo::new("stale-disk");
    repo.write("config.toml", "port = 8080\nhost = a\n");
    let staged = repo.exec(
        "alice",
        &replace_line("config.toml", "port = 8080", &["port = 9090"]),
    );
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));

    repo.write("config.toml", "port = 7070\nhost = a\n");
    let stale = repo.exec(
        "alice",
        &replace_line("config.toml", "host = a", &["host = b"]),
    );
    assert_eq!(stale.status.code(), Some(4), "{}", text(&stale));
    let stale_text = text(&stale);
    assert!(
        stale_text.starts_with("error: STALE config.toml ("),
        "{stale_text}"
    );
    assert_eq!(
        masked(&repo.ok("alice", &["log"])),
        "#1 [staged] <time> alice (+1 -1) config.toml - \n"
    );

    let commit = repo.run("alice", &["commit"], None);
    assert_eq!(commit.status.code(), Some(4), "{}", text(&commit));
    assert_eq!(repo.read("config.toml"), "port = 7070\nhost = a\n");
}

#[test]
fn failing_pattern_exits_3_and_changes_no_buffer() {
    let repo = Repo::new("check-fails");
    repo.write("a.txt", "alpha\nbeta\n");
    repo.write("b.txt", "gamma\n");
    let program = r#"replace(
    file="a.txt",
    old=r"""
alpha
""",
    new=r"""
ALPHA
""",
)
replace(
    files=["b.txt"],
    find=r"""delta""",
    new=r"""GAMMA""",
)
"#;

    let out = repo.exec("alice", program);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    assert!(text(&out).ends_with(NOTHING_STAGED_TAIL), "{}", text(&out));

    assert_eq!(repo.ok("alice", &["diff"]), "");
    assert_eq!(repo.ok("alice", &["log"]), "no transactions\n");
    assert_eq!(
        repo.ok("alice", &["peek", "a.txt:1-2"]),
        "a.txt@v1  1-2 (2/2 lines)\n1|alpha\n2|beta\n"
    );
}

#[test]
fn bad_notation_exits_3_and_stages_nothing() {
    let repo = Repo::new("bad-notation");
    repo.write("a.txt", "alpha\n");

    let out = repo.exec(
        "alice",
        r#"replace(
    file="a.txt",
)
"#,
    );
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    let out_text = text(&out);
    assert!(
        out_text.starts_with("error: replace has no argument old\n --> program:3\n"),
        "{out_text}"
    );
    assert!(out_text.ends_with(NOTHING_STAGED_TAIL), "{out_text}");

    assert_eq!(repo.ok("alice", &["log"]), "no transactions\n");
    assert_eq!(
        repo.ok("alice", &["status"]),
        format!(
            "root: {}  open: 0  dirty: 0  staged_tx: 0\n",
            repo.root_text()
        )
    );
}

#[test]
fn a_bare_undo_takes_the_latest_of_its_actor() {
    let repo = Repo::new("undo");
    repo.write("a.txt", "alpha\n");
    repo.write("b.txt", "beta\n");
    let first = repo.exec("alice", &replace_line("a.txt", "alpha", &["ALPHA"]));
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    let second = repo.exec("bob", &replace_line("b.txt", "beta", &["BETA"]));
    assert_eq!(second.status.code(), Some(0), "{}", text(&second));

    // A refusal exits 3, the request-failure code, not 2.
    let refused = repo.run("carol", &["undo"], None);
    assert_eq!(refused.status.code(), Some(3), "{}", text(&refused));
    assert_eq!(
        text(&refused),
        "no staged transaction by carol to undo; pass an id to undo one of another actor\n"
    );
    assert_eq!(
        masked(&repo.ok("alice", &["log"])),
        // Suspected bug: an empty intent still prints the " - " separator.
        "#2 [staged] <time> bob (+1 -1) b.txt - \n#1 [staged] <time> alice (+1 -1) a.txt - \n"
    );

    // The later tx of bob is in another file, so it does not block alice.
    assert_eq!(repo.ok("alice", &["undo"]), "UNDONE tx#1\n");
    assert_eq!(repo.ok("bob", &["undo"]), "UNDONE tx#2\n");
    assert_eq!(repo.ok("alice", &["diff"]), "");
    assert_eq!(
        repo.ok("alice", &["peek", "a.txt:1-1"]),
        "a.txt@v3  1-1 (1/1 lines)\n1|alpha\n"
    );
}

#[test]
fn undo_by_id_reverts_another_actors_transaction() {
    let repo = Repo::new("undo-id");
    repo.write("a.txt", "alpha\n");
    let staged = repo.exec("bob", &replace_line("a.txt", "alpha", &["ALPHA"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));

    assert_eq!(repo.ok("alice", &["undo", "1"]), "UNDONE tx#1\n");
    assert_eq!(repo.ok("alice", &["diff"]), "");
}

/// Commit one edit, then overwrite the file outside tx.
fn stale_buffer_repo(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.write("demo.txt", "alpha\nbeta\ngamma\n");
    let staged = repo.exec("bot-a", &replace_line("demo.txt", "beta", &["BETA"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));
    assert_eq!(
        repo.ok("bot-a", &["commit"]),
        "COMMITTED 1 files: demo.txt\n"
    );
    repo.write("demo.txt", "external-one\nexternal-two\n");
    repo
}

/// The reloaded buffer keeps its row and its version, so an older version
/// stays stale in the next process.
fn assert_reloaded_buffer_kept(repo: &Repo) {
    assert_eq!(
        repo.ok("bot-a", &["status"]),
        format!(
            "root: {}  open: 1  dirty: 0  staged_tx: 0\n",
            repo.root_text()
        )
    );
    assert_eq!(
        repo.ok("bot-a", &["peek", "demo.txt:1-2"]),
        "demo.txt@v4  1-2 (2/2 lines)\n1|external-one\n2|external-two\n"
    );
}

#[test]
fn committed_clean_buffer_stays_open_in_the_next_process() {
    let repo = Repo::new("clean-buffer");
    repo.write("demo.txt", "alpha\nbeta\n");
    let staged = repo.exec("bot-a", &replace_line("demo.txt", "beta", &["BETA"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));
    assert_eq!(
        repo.ok("bot-a", &["commit"]),
        "COMMITTED 1 files: demo.txt\n"
    );

    assert_eq!(
        repo.ok("bot-a", &["status"]),
        format!(
            "root: {}  open: 1  dirty: 0  staged_tx: 0\n",
            repo.root_text()
        )
    );
    assert_eq!(
        repo.ok("bot-a", &["peek", "demo.txt:1-2"]),
        "demo.txt@v2  1-2 (2/2 lines)\n1|alpha\n2|BETA\n"
    );
}

#[test]
fn peek_after_external_write_keeps_the_reloaded_version() {
    let repo = stale_buffer_repo("stale-peek");
    assert_eq!(
        repo.ok("bot-a", &["peek", "demo.txt:1-2"]),
        "demo.txt@v4  1-2 (2/2 lines)\n1|external-one\n2|external-two\n"
    );
    assert_reloaded_buffer_kept(&repo);
}

#[test]
fn find_after_external_write_keeps_the_reloaded_version() {
    let repo = stale_buffer_repo("stale-find");
    assert_eq!(
        repo.ok("bot-a", &["find", "external"]),
        "demo.txt@v4\n1:external-one\n2:external-two\n"
    );
    assert_reloaded_buffer_kept(&repo);
}

#[test]
fn failed_exec_after_external_write_keeps_the_reloaded_version() {
    let repo = stale_buffer_repo("stale-exec");
    let out = repo.exec("bot-a", &replace_line("demo.txt", "alpha", &["ALPHA"]));
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    let out_text = text(&out);
    assert!(
        out_text.starts_with("error: `old` is not in demo.txt\n"),
        "{out_text}"
    );
    assert!(out_text.ends_with(NOTHING_STAGED_TAIL), "{out_text}");
    assert_reloaded_buffer_kept(&repo);
}

#[test]
fn reload_by_another_actor_keeps_a_stale_read_of_a_clean_buffer() {
    let repo = Repo::new("reload-keeps-reads");
    repo.write("f.txt", "x\nx\nx\nx\nx\n");
    repo.ok("bot-a", &["peek", "f.txt:1-5"]);
    repo.write("f.txt", "y\ny\ny\nx\nx\ny\ny\n");
    repo.ok("bot-b", &["reload", "f.txt"]);

    // Bot-a still holds v1 of the old text, so its edit must not apply.
    let out = repo.exec("bot-a", &delete_span("f.txt", "y\ny\ny", "x\nx"));
    assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    assert_eq!(repo.read("f.txt"), "y\ny\ny\nx\nx\ny\ny\n");
}

#[test]
fn a_row_that_reload_drops_does_not_hand_out_its_versions_again() {
    let repo = Repo::new("reload-drop-v2");
    repo.write("f.txt", "one\ntwo\ntwo\n");
    let first = repo.exec("bot-a", &replace_line("f.txt", "one", &["ONE"]));
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    repo.ok("bot-a", &["commit"]);
    repo.ok("alice", &["peek", "f.txt:1-2"]);

    fs::remove_file(repo.dir.join("f.txt")).expect("remove");
    repo.ok("bot-a", &["reload"]);
    repo.write("f.txt", "two\ntwo\nONE\n");
    let again = repo.exec("bot-a", &append_x("f.txt"));
    assert_eq!(again.status.code(), Some(0), "{}", text(&again));
    repo.ok("bot-a", &["commit"]);

    // Alice still holds v2 of the dropped row.
    let out = repo.exec("alice", &delete_span("f.txt", "ONE", "x"));
    assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    assert_eq!(repo.read("f.txt"), "two\ntwo\nONE\nx\n");
}

#[test]
fn commit_takes_a_path_that_is_named_twice() {
    let repo = Repo::new("commit-twice");
    repo.write("other.txt", "one\n");
    let create = r#"create(
    file="n.txt",
    new=r"""
x
""",
)
"#;
    assert_eq!(repo.exec("bot-a", create).status.code(), Some(0));
    assert_eq!(
        repo.exec("bot-a", &append_x("other.txt")).status.code(),
        Some(0)
    );
    repo.ok("bot-a", &["commit", "n.txt", "./n.txt", "other.txt"]);
    assert_eq!(repo.read("other.txt"), "one\nx\n");
}

#[test]
fn delete_file_lives_across_processes_until_its_commit() {
    let repo = Repo::new("delete-file");
    repo.write("src/old.rs", "fn old() {}\n");
    repo.write("empty.txt", "");
    let program =
        "delete_file(\n    file=\"src/old.rs\",\n)\ndelete_file(\n    file=\"empty.txt\",\n)\n";
    let staged = repo.exec("bot-a", program);
    assert_eq!(
        text(&staged),
        "OK tx#1 line 1: delete_file src/old.rs@v2 (-1)\nOK tx#1 line 4: delete_file empty.txt@v2 (-0)\n"
    );
    assert_eq!(repo.read("src/old.rs"), "fn old() {}\n");
    let listed = repo.run("bot-b", &["ls"], None);
    assert_eq!(text(&listed), "0 files\n");
    let found = repo.run("bot-b", &["find", "old"], None);
    assert_eq!(text(&found), "0 matches\n");
    let peek = repo.run("bot-b", &["peek", "src/old.rs"], None);
    assert_eq!(peek.status.code(), Some(3));
    assert_eq!(
        text(&peek),
        "src/old.rs is deleted in staged tx#1 by bot-a\n"
    );

    repo.ok("bot-a", &["undo"]);
    let back = repo.ok("bot-b", &["peek", "src/old.rs"]);
    assert!(back.contains("1|fn old() {}\n"), "{back}");

    assert_eq!(repo.exec("bot-a", program).status.code(), Some(0));
    let committed = repo.ok("bot-a", &["commit"]);
    assert!(committed.starts_with("COMMITTED 2 files: "), "{committed}");
    assert!(!repo.dir.join("src/old.rs").exists());
    assert!(!repo.dir.join("empty.txt").exists());
    let again = repo.exec("bot-a", program);
    assert!(text(&again).contains("file src/old.rs does not exist"));
}

#[cfg(unix)]
#[test]
fn delete_file_refuses_a_symlink_and_a_protected_path() {
    let repo = Repo::new("delete-refused");
    repo.write("real.txt", "one\n");
    repo.write(".git/config", "x\n");
    std::os::unix::fs::symlink("real.txt", repo.dir.join("link.txt")).expect("symlink");
    for (path, want) in [
        ("link.txt", "link.txt is a symlink"),
        (".git/config", "tx does not write '.git/config'"),
        (".tx/state.db", "is inside .tx/"),
        ("../x", "escapes workspace root"),
    ] {
        let out = repo.exec("bot-a", &format!("delete_file(\n    file=\"{path}\",\n)\n"));
        assert_eq!(out.status.code(), Some(3), "{}", text(&out));
        assert!(text(&out).contains(want), "{}", text(&out));
    }
    assert_eq!(repo.read("real.txt"), "one\n");
}

#[cfg(unix)]
#[test]
fn rename_file_keeps_the_mode_across_processes() {
    use std::os::unix::fs::PermissionsExt as _;

    let repo = Repo::new("rename-file");
    repo.write("run.sh", "#!/bin/sh\necho hi\n");
    let mode = fs::Permissions::from_mode(0o750);
    fs::set_permissions(repo.dir.join("run.sh"), mode).expect("chmod");
    let rename = |from: &str, to: &str| {
        let program = format!("rename_file(\n    file=\"{from}\",\n    to=\"{to}\",\n)\n");
        let out = repo.exec("bot-a", &program);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    };
    rename("run.sh", "a.sh");
    rename("a.sh", "bin/b.sh");
    let undone = repo.ok("bot-a", &["undo"]);
    assert_eq!(undone, "UNDONE tx#2\n");
    rename("a.sh", "bin/c.sh");
    let found = repo.run("bot-b", &["find", "echo"], None);
    assert_eq!(text(&found), "bin/c.sh@v2\n2:echo hi\n");
    repo.ok("bot-a", &["commit"]);
    assert_eq!(repo.read("bin/c.sh"), "#!/bin/sh\necho hi\n");
    let meta = fs::metadata(repo.dir.join("bin/c.sh")).expect("metadata");
    assert_eq!(meta.permissions().mode() & 0o777, 0o750);
    assert!(!repo.dir.join("run.sh").exists() && !repo.dir.join("a.sh").exists());
}

#[test]
fn find_from_stdin_says_when_its_input_was_cut() {
    let repo = Repo::new("cut-input");
    repo.write("a.txt", "hay\n");
    let cut = "a.txt@v1\n... 3 more files\n";
    let out = repo.run("bot-a", &["find", "hay", "-"], Some(cut));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("... 3 more files"), "{err}");
}

#[test]
fn tx_dropped_by_the_log_cap_does_not_stay_staged() {
    let repo = Repo::new("log-cap");
    repo.write("a.txt", "start\n");
    repo.write("b.txt", "start\n");
    repo.write("c.txt", "start\n");
    for path in ["a.txt", "c.txt"] {
        let oldest = repo.exec("bot-a", &append_x(path));
        assert_eq!(oldest.status.code(), Some(0), "{}", text(&oldest));
    }

    // Appends to b.txt need no version, so the processes can run at once.
    let workers = 8;
    thread::scope(|scope| {
        for worker in 0..workers {
            let repo = &repo;
            scope.spawn(move || {
                for _ in (worker..tx_app::FINISHED_TX_LIMIT).step_by(workers) {
                    let out = repo.exec("bot-a", &append_x("b.txt"));
                    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
                }
            });
        }
    });
    repo.ok("bot-a", &["commit", "b.txt"]);
    // The log now holds the limit of finished txs; this commit finishes and drops tx#1.
    assert_eq!(
        repo.ok("bot-a", &["commit", "a.txt"]),
        "COMMITTED 1 files: a.txt\n"
    );
    assert_eq!(repo.read("a.txt"), "start\nx\n");
    // The same for an undo.
    assert_eq!(repo.ok("bot-a", &["undo", "2"]), "UNDONE tx#2\n");

    let status = repo.ok("bot-a", &["status"]);
    assert!(status.ends_with("dirty: 0  staged_tx: 0\n"), "{status}");
    assert_eq!(repo.ok("bot-a", &["diff"]), "");
}

fn fixture_repo() -> Repo {
    let repo = Repo::new("snapshot");
    repo.write("notes.txt", "one\ntwo\nthree\nfour\nfive\n");
    repo.write("src/a.rs", "fn a() {\n    1\n}\n");
    let upper = repo.run(
        "alice",
        &["exec", "--intent", "upper two"],
        Some(&replace_line("notes.txt", "two", &["TWO"])),
    );
    assert_eq!(upper.status.code(), Some(0), "{}", text(&upper));
    let bump = repo.run(
        "bob",
        &["exec", "--intent", "bump"],
        Some(
            r#"replace(
    files=["src/a.rs"],
    find=r"""1""",
    new=r"""2""",
)
"#,
        ),
    );
    assert_eq!(bump.status.code(), Some(0), "{}", text(&bump));
    repo
}

const NOTES_DIFF: &str =
    "--- a/notes.txt\n+++ b/notes.txt\n@@ -1,5 +1,5 @@\n one\n-two\n+TWO\n three\n four\n five\n";
const RS_DIFF: &str =
    "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,3 @@\n fn a() {\n-    1\n+    2\n }\n";

#[test]
fn status_log_and_agents_output_on_a_fixed_fixture() {
    let repo = fixture_repo();
    assert_eq!(
        repo.ok("carol", &["status"]),
        format!(
            "root: {}  open: 2  dirty: 2  staged_tx: 2\n  M notes.txt@v2\n  M src/a.rs@v2\n",
            repo.root_text()
        )
    );
    assert_eq!(
        masked(&repo.ok("carol", &["log"])),
        "#2 [staged] <time> bob (+1 -1) src/a.rs - bump\n#1 [staged] <time> alice (+1 -1) notes.txt - upper two\n"
    );
    assert_eq!(
        masked(&repo.ok("carol", &["log", "--by", "alice"])),
        "#1 [staged] <time> alice (+1 -1) notes.txt - upper two\n"
    );
    assert_eq!(
        masked(&repo.ok("carol", &["agents"])),
        "alice  tx:1 (staged:1)  +1 -1  last: <time>  files: notes.txt\nbob  tx:1 (staged:1)  +1 -1  last: <time>  files: src/a.rs\n"
    );
}

#[test]
fn diff_output_on_a_fixed_fixture() {
    let repo = fixture_repo();
    assert_eq!(
        repo.ok("carol", &["diff"]),
        format!("{NOTES_DIFF}{RS_DIFF}")
    );
    assert_eq!(
        repo.ok("carol", &["diff", "--by", "alice"]),
        format!("# tx#1 alice - upper two\n{NOTES_DIFF}")
    );
    assert_eq!(repo.ok("carol", &["diff", "src/a.rs"]), RS_DIFF);
}

#[test]
fn eight_processes_exec_on_separate_spans_of_one_file_and_all_apply() {
    let repo = Repo::new("eight");
    let count = 8;
    let mut original = String::new();
    let mut expected = String::new();
    for index in 1..=count {
        let _ = writeln!(original, "line{index}");
        let _ = writeln!(expected, "LINE{index}\nEXTRA{index}");
    }
    repo.write("notes.txt", &original);
    // Start the workspace first. On macOS a child spawned in parallel can inherit the
    // pipe ends of another child; a long-lived process holding one blocks that read.
    assert_eq!(repo.ok("worker-1", &["log"]), "no transactions\n");

    thread::scope(|scope| {
        for index in 1..=count {
            let repo = &repo;
            scope.spawn(move || {
                let anchor = format!("line{index}");
                let upper = format!("LINE{index}");
                let extra = format!("EXTRA{index}");
                let program = replace_line("notes.txt", &anchor, &[&upper, &extra]);
                let out = repo.exec(&format!("worker-{index}"), &program);
                assert_eq!(out.status.code(), Some(0), "worker {index}: {}", text(&out));
            });
        }
    });

    let status = repo.ok("worker-1", &["status"]);
    assert!(
        status.ends_with("dirty: 1  staged_tx: 8\n  M notes.txt@v9\n"),
        "{status}"
    );
    assert_eq!(
        repo.ok("worker-1", &["commit", "--all"]),
        "COMMITTED 1 files: notes.txt\n"
    );
    assert_eq!(repo.read("notes.txt"), expected);
}

#[test]
fn a_commit_of_two_new_files_that_differ_only_by_case_loses_no_text() {
    let repo = Repo::new("case-twin");
    for (file, new) in [("Foo.txt", "first"), ("foo.txt", "second")] {
        let program =
            format!("create(\n    file=\"{file}\",\n    new=r\"\"\"\n{new}\n\"\"\",\n)\n");
        let out = repo.exec("bot", &program);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    }
    repo.run("bot", &["commit"], None);
    // A disk that ignores case has room for one of them. The other stays staged.
    let kept = repo.read("Foo.txt") + &repo.read("foo.txt") + &repo.ok("bot", &["diff"]);
    assert!(kept.contains("first"), "{kept}");
    assert!(kept.contains("second"), "{kept}");
}

#[test]
fn reload_drops_edits_of_a_path_that_became_a_symlink() {
    let repo = Repo::new("reload-moved");
    repo.write("a.txt", "one\n");
    repo.write("b.txt", "bee\n");
    assert_eq!(
        repo.exec("bot-a", &append_x("a.txt")).status.code(),
        Some(0)
    );
    fs::remove_file(repo.dir.join("a.txt")).expect("remove");
    std::os::unix::fs::symlink("b.txt", repo.dir.join("a.txt")).expect("symlink");

    repo.ok("bot-a", &["reload", "./a.txt"]);
    let status = repo.ok("bot-a", &["status"]);
    assert!(status.contains("dirty: 0"), "{status}");
    assert_eq!(repo.read("b.txt"), "bee\n");
}

#[test]
fn one_peek_reads_many_spans_of_many_files() {
    let repo = Repo::new("peek-batch");
    repo.write("a.txt", "one\ntwo\nthree\nfour\n");
    repo.write("b.rs", "fn b() {\n    1\n}\n");
    repo.write("7", "seven\n");
    repo.write("c:d.txt", "colon\n");
    assert_eq!(
        repo.ok(
            "bot",
            &["peek", "a.txt:1-2,4", "b.rs:brace:1,2", "./7", "c:d.txt"]
        ),
        "a.txt@v1  1-2 (2/4 lines)\n1|one\n2|two\n\
         a.txt@v1  4-4 (1/4 lines)\n4|four\n\
         b.rs@v1  1-3 (3/3 lines)\n1|fn b() {\n2|    1\n3|}\n\
         b.rs@v1  2-2 (1/3 lines)\n2|    1\n\
         7@v1  1-1 (1/1 lines)\n1|seven\n\
         c:d.txt@v1  1-1 (1/1 lines)\n1|colon\n"
    );

    // One bad target does not cost the others a second call.
    let partial = repo.run("bot", &["peek", "a.txt:1", "gone.txt:4", "b.rs:2"], None);
    assert_eq!(partial.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&partial.stdout),
        "a.txt@v1  1-1 (1/4 lines)\n1|one\nb.rs@v1  2-2 (1/3 lines)\n2|    1\n"
    );
    assert!(text(&partial).starts_with("cannot read gone.txt"));
}

#[test]
fn one_outline_opens_many_folds_of_many_files() {
    let repo = Repo::new("outline-batch");
    repo.write("a.py", "def a():\n    pass\ndef b():\n    pass\n");
    repo.write("b.txt", "other\n");
    assert_eq!(
        repo.ok("bot", &["outline", "a.py:1,3", "b.txt"]),
        "a.py@v1  outline 1-2 (2/2 lines)\n1|def a():\n2|    pass\n\
         a.py@v1  outline 3-4 (2/2 lines)\n3|def b():\n4|    pass\n\
         b.txt@v1  outline (1/1 lines)\n1|other\n"
    );
}

#[test]
fn bad_lines_in_a_batch_are_a_usage_error_and_read_nothing() {
    let repo = Repo::new("batch-usage");
    repo.write("a.txt", "one\ntwo\n");
    for args in [
        ["peek", "a.txt:1", "a.txt:1..2"],
        ["peek", "a.txt:1", "a.txt:2-"],
        ["peek", "a.txt:1", "a.txt:1:2"],
        ["peek", "a.txt:1", "a.txt:1,"],
        ["peek", "a.txt:1", "a.txt:L1-L2"],
        // Lines on their own: the old form, and a list with a space in it.
        ["peek", "a.txt", "1..2"],
        ["peek", "a.txt", "1-2"],
        ["peek", "a.txt", "2"],
        ["peek", "a.txt", "brace:1"],
        ["peek", "a.txt:1", "-"],
        ["peek", "-", "a.txt:1"],
        ["outline", "a.txt:1", "a.txt:1-2"],
        ["outline", "a.txt", "1"],
        ["outline", "a.txt:1", "-"],
        ["outline", "-", "a.txt:1"],
    ] {
        let out = repo.run("bot", &args, Some("a.txt@v1\n1:one\n"));
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

/// tx#1 edits src/a.txt, tx#2 edits src/a.txt and lib/b.txt, tx#3 edits
/// lib/c.txt for bob. The others are for alice.
fn batch_repo(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.write("src/a.txt", "a\n");
    repo.write("lib/b.txt", "b\n");
    repo.write("lib/c.txt", "c\n");
    let both = replace_line("src/a.txt", "a1", &["a2"]) + &replace_line("lib/b.txt", "b", &["b2"]);
    for (actor, program) in [
        ("alice", replace_line("src/a.txt", "a", &["a1"])),
        ("alice", both),
        ("bob", replace_line("lib/c.txt", "c", &["c3"])),
    ] {
        let out = repo.exec(actor, &program);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    }
    repo
}

/// The ids in the reply of `tx log`, in order.
fn logged(reply: &str) -> Vec<&str> {
    let mut ids = Vec::new();
    for line in reply.lines() {
        ids.extend(line.split(' ').next());
    }
    ids
}

#[test]
fn log_and_diff_take_many_paths_and_directories() {
    let repo = batch_repo("log-batch");
    let log = repo.ok("alice", &["log", "src/a.txt", "lib/b.txt"]);
    assert_eq!(logged(&log), ["#2", "#1"]);
    assert_eq!(logged(&repo.ok("alice", &["log", "lib"])), ["#3", "#2"]);
    assert_eq!(logged(&repo.ok("alice", &["log", "."])), ["#3", "#2", "#1"]);
    let json = repo.ok("alice", &["log", "--json", "src", "lib/c.txt"]);
    let rows: serde_json::Value = serde_json::from_str(&json).expect("one JSON document");
    assert_eq!(rows.as_array().map(Vec::len), Some(3));

    let src_a = "--- a/src/a.txt\n+++ b/src/a.txt\n@@ -1 +1 @@\n-a\n+a2\n";
    let lib_b = "--- a/lib/b.txt\n+++ b/lib/b.txt\n@@ -1 +1 @@\n-b\n+b2\n";
    let lib_c = "--- a/lib/c.txt\n+++ b/lib/c.txt\n@@ -1 +1 @@\n-c\n+c3\n";
    // A file that two paths name prints once.
    let named = repo.ok("alice", &["diff", "src/a.txt", "lib/b.txt", "src"]);
    assert_eq!(named, format!("{lib_b}{src_a}"));
    assert_eq!(
        repo.ok("alice", &["diff", "lib"]),
        format!("{lib_b}{lib_c}")
    );
    let own = repo.ok("alice", &["diff", "--by", "alice", "lib"]);
    assert_eq!(own, format!("# tx#2 alice - \n{lib_b}"));
    // The ids print in the order of the call, each narrowed to the paths.
    let picked = repo.ok("alice", &["diff", "--tx", "3", "--tx", "2", "lib"]);
    assert_eq!(picked, format!("{lib_c}{lib_b}"));
    // A directory is no prefix of another name.
    assert_eq!(repo.ok("alice", &["diff", "li"]), "");
}

#[test]
fn undo_takes_many_ids_or_none_of_them() {
    let repo = batch_repo("undo-batch");
    let before = repo.ok("alice", &["diff"]);
    // tx#2 edits a file of tx#1, and no staged transaction has the id 9.
    for args in [["undo", "3", "1"], ["undo", "3", "9"]] {
        let refused = repo.run("alice", &args, None);
        assert_eq!(refused.status.code(), Some(3), "{}", text(&refused));
        assert_eq!(String::from_utf8_lossy(&refused.stdout), "");
        assert_eq!(repo.ok("alice", &["diff"]), before);
    }
    assert!(repo.ok("alice", &["status"]).contains("staged_tx: 3\n"));

    let undone = repo.ok("alice", &["undo", "1", "2", "1"]);
    assert_eq!(undone, "UNDONE tx#2\nUNDONE tx#1\n");
    assert_eq!(repo.ok("alice", &["diff", "src", "lib/b.txt"]), "");
    assert!(repo.ok("alice", &["status"]).contains("staged_tx: 1\n"));
}

#[test]
fn commit_and_reload_take_a_directory() {
    let repo = Repo::new("dir-batch");
    for path in ["src/a.txt", "src/deep/b.txt", "src/bob.txt", "srcs.txt"] {
        repo.write(path, "old\n");
        let actor = if path == "src/bob.txt" {
            "bob"
        } else {
            "alice"
        };
        let out = repo.exec(actor, &replace_line(path, "old", &["new"]));
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    }
    // As a bare commit, a directory takes only the files of the actor.
    let written = repo.ok("alice", &["commit", "src"]);
    assert!(written.starts_with("COMMITTED 2 files: "), "{written}");
    assert_eq!(repo.read("src/a.txt"), "new\n");
    assert_eq!(repo.read("src/deep/b.txt"), "new\n");
    assert_eq!(repo.read("src/bob.txt"), "old\n");
    assert_eq!(repo.read("srcs.txt"), "old\n");

    repo.ok("alice", &["reload", "src/"]);
    assert_eq!(repo.ok("alice", &["diff", "src"]), "");
    assert!(repo.ok("alice", &["diff"]).contains("srcs.txt"));
}
