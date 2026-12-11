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

    /// Make the next command start from stored state only.
    ///
    /// Today a background process keeps the workspace in memory, so this
    /// stops it. When every command runs in its own process, this is a no-op.
    fn restart(&self) {
        let _ = run_tx(&self.dir, "", &["shutdown"], None);
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        self.restart();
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

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A `replace` of one line read at a version, with one or more new lines.
fn replace_line(file: &str, line: usize, anchor: &str, new_lines: &[&str]) -> String {
    let mut program = format!(
        "replace {{\n  file {{ {file} }}\n  target {{ lines {line}..{line} }}\n  first {{ {anchor} }}\n  last {{ {anchor} }}\n"
    );
    if let [only] = new_lines {
        let _ = writeln!(program, "  with {{ {only} }}");
    } else {
        program.push_str("  with {\n");
        for new_line in new_lines {
            let _ = writeln!(program, "    {new_line}");
        }
        program.push_str("  }\n");
    }
    program.push_str("}\n");
    program
}

fn append_x(file: &str) -> String {
    format!("insert {{\n  file {{ {file} }}\n  place {{ after last line }}\n  with {{ x }}\n}}\n")
}

const NOTHING_STAGED_TAIL: &str = "error: program rejected with 1 error; nothing staged\n";

#[test]
fn exec_stages_without_touching_disk_and_commit_writes_disk() {
    let repo = Repo::new("stage-commit");
    repo.write("notes.txt", "one\ntwo\nthree\n");

    let staged = repo.exec("alice", &replace_line("notes.txt@v1", 2, "two", &["TWO"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));
    assert_eq!(
        text(&staged),
        "OK tx#1 line 1: replace notes.txt@v2 2..2 (+1 -1)\n1|one\n2|TWO\n3|three\n"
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
fn staged_edits_survive_across_processes_and_a_restart() {
    let repo = Repo::new("survive");
    repo.write("notes.txt", "one\ntwo\nthree\n");
    let staged = repo.exec("alice", &replace_line("notes.txt@v1", 2, "two", &["TWO"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));

    let expected_status = format!(
        "root: {}  open: 1  dirty: 1  staged_tx: 1\n  M notes.txt@v2\n",
        repo.root_text()
    );
    assert_eq!(repo.ok("bob", &["status"]), expected_status);
    assert_eq!(
        repo.ok("bob", &["peek", "notes.txt", "1..3"]),
        "notes.txt@v2  1..3 (3/3 lines)\n1|one\n2|TWO\n3|three\n"
    );

    repo.restart();
    assert_eq!(repo.ok("bob", &["status"]), expected_status);
    assert_eq!(repo.read("notes.txt"), "one\ntwo\nthree\n");
    // The version read before the restart is still valid for a new edit.
    let next = repo.exec(
        "alice",
        &replace_line("notes.txt@v2", 3, "three", &["THREE"]),
    );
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
        &replace_line("notes.txt@v1", 1, "line1", &["LINE1", "EXTRA"]),
    );
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    // bot-b read v1; its line 5 is line 6 after bot-a's extra line.
    let second = repo.exec(
        "bot-b",
        &replace_line("notes.txt@v1", 5, "line5", &["LINE5"]),
    );
    assert_eq!(second.status.code(), Some(0), "{}", text(&second));
    assert_eq!(
        text(&second),
        "OK tx#2 line 1: replace notes.txt@v3 6..6 (+1 -1)\n5|line4\n6|LINE5\n"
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
fn overlapping_edit_on_an_old_version_conflicts_with_exit_2_and_stages_nothing() {
    let repo = Repo::new("overlap");
    repo.write("notes.txt", "one\ntwo\nthree\n");
    let first = repo.exec("alice", &replace_line("notes.txt@v1", 2, "two", &["TWO"]));
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));

    // The plan expected exit 4 here; today an overlap with a staged edit is a conflict, exit 2.
    let clash = repo.exec("bob", &replace_line("notes.txt@v1", 2, "two", &["CLASH"]));
    assert_eq!(clash.status.code(), Some(2), "{}", text(&clash));
    let clash_text = text(&clash);
    assert!(
        clash_text.starts_with(
            "error: CONFLICT notes.txt@v2 (tx#1 alice): overlapping edit at 2..2 conflicts with 2..2\n"
        ),
        "{clash_text}"
    );
    assert!(clash_text.ends_with(NOTHING_STAGED_TAIL), "{clash_text}");

    assert_eq!(
        repo.ok("bob", &["log"]),
        "#1 [staged] alice (+1 -1) notes.txt - \n"
    );
    assert_eq!(
        repo.ok("bob", &["peek", "notes.txt", "2..2"]),
        "notes.txt@v2  2..2 (1/3 lines)\n2|TWO\n"
    );
}

#[test]
fn external_write_under_a_dirty_buffer_is_stale_with_exit_4_and_stages_nothing() {
    let repo = Repo::new("stale-disk");
    repo.write("config.toml", "port = 8080\nhost = a\n");
    let staged = repo.exec(
        "alice",
        &replace_line("config.toml@v1", 1, "port", &["port = 9090"]),
    );
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));

    repo.write("config.toml", "port = 7070\nhost = a\n");
    let stale = repo.exec(
        "alice",
        &replace_line("config.toml@v2", 2, "host", &["host = b"]),
    );
    assert_eq!(stale.status.code(), Some(4), "{}", text(&stale));
    let stale_text = text(&stale);
    assert!(
        stale_text.starts_with("error: STALE config.toml ("),
        "{stale_text}"
    );
    assert_eq!(
        repo.ok("alice", &["log"]),
        "#1 [staged] alice (+1 -1) config.toml - \n"
    );

    let commit = repo.run("alice", &["commit"], None);
    assert_eq!(commit.status.code(), Some(4), "{}", text(&commit));
    assert_eq!(repo.read("config.toml"), "port = 7070\nhost = a\n");
}

#[test]
fn failing_check_exits_2_and_changes_no_buffer() {
    let repo = Repo::new("check-fails");
    repo.write("a.txt", "alpha\nbeta\n");
    repo.write("b.txt", "gamma\n");
    let program = "replace {\n  file { a.txt }\n  target { line }\n  where { alpha }\n  with { ALPHA }\n}\n\nsub {\n  file { b.txt }\n  target { all lines }\n  find { gamma }\n  with { GAMMA }\n  expect { 2 }\n}\n";

    let out = repo.exec("alice", program);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).ends_with(NOTHING_STAGED_TAIL), "{}", text(&out));

    assert_eq!(repo.ok("alice", &["diff"]), "");
    assert_eq!(repo.ok("alice", &["log"]), "no transactions\n");
    assert_eq!(
        repo.ok("alice", &["peek", "a.txt", "1..2"]),
        "a.txt@v1  1..2 (2/2 lines)\n1|alpha\n2|beta\n"
    );
}

#[test]
fn bad_notation_exits_3_and_stages_nothing() {
    let repo = Repo::new("bad-notation");
    repo.write("a.txt", "alpha\n");

    let out = repo.exec("alice", "replace {\n  file { a.txt }\n}\n");
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    let out_text = text(&out);
    assert!(
        out_text.starts_with(
            "error: replace statement has no \u{60}target\u{60} field\n --> program:3\n"
        ),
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
fn undo_reverts_own_latest_and_a_bare_undo_refuses_another_actors() {
    let repo = Repo::new("undo");
    repo.write("a.txt", "alpha\n");
    repo.write("b.txt", "beta\n");
    let first = repo.exec("alice", &replace_line("a.txt@v1", 1, "alpha", &["ALPHA"]));
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    let second = repo.exec("bob", &replace_line("b.txt@v1", 1, "beta", &["BETA"]));
    assert_eq!(second.status.code(), Some(0), "{}", text(&second));

    // A refusal exits 3, the request-failure code, not 2.
    let refused = repo.run("alice", &["undo"], None);
    assert_eq!(refused.status.code(), Some(3), "{}", text(&refused));
    assert_eq!(
        text(&refused),
        "latest staged tx#2 is by bob; pass its id to undo it\n"
    );
    assert_eq!(
        repo.ok("alice", &["log"]),
        // Suspected bug: an empty intent still prints the " - " separator.
        "#2 [staged] bob (+1 -1) b.txt - \n#1 [staged] alice (+1 -1) a.txt - \n"
    );

    assert_eq!(repo.ok("bob", &["undo"]), "REVERTED tx#2\n");
    assert_eq!(repo.ok("alice", &["undo"]), "REVERTED tx#1\n");
    assert_eq!(repo.ok("alice", &["diff"]), "");
    assert_eq!(
        repo.ok("alice", &["peek", "a.txt", "1..1"]),
        "a.txt@v3  1..1 (1/1 lines)\n1|alpha\n"
    );
}

#[test]
fn undo_by_id_reverts_another_actors_transaction() {
    let repo = Repo::new("undo-id");
    repo.write("a.txt", "alpha\n");
    let staged = repo.exec("bob", &replace_line("a.txt@v1", 1, "alpha", &["ALPHA"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));

    assert_eq!(repo.ok("alice", &["undo", "1"]), "REVERTED tx#1\n");
    assert_eq!(repo.ok("alice", &["diff"]), "");
}

/// Commit one edit, then overwrite the file outside tx.
fn stale_buffer_repo(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.write("demo.txt", "alpha\nbeta\ngamma\n");
    let staged = repo.exec("bot-a", &replace_line("demo.txt@v1", 2, "beta", &["BETA"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));
    assert_eq!(
        repo.ok("bot-a", &["commit"]),
        "COMMITTED 1 files: demo.txt\n"
    );
    repo.write("demo.txt", "external-one\nexternal-two\n");
    repo
}

/// After a restart the stale buffer is gone and peek reads the disk text.
fn assert_stale_buffer_dropped(repo: &Repo) {
    repo.restart();
    assert_eq!(
        repo.ok("bot-a", &["status"]),
        format!(
            "root: {}  open: 0  dirty: 0  staged_tx: 0\n",
            repo.root_text()
        )
    );
    assert_eq!(
        repo.ok("bot-a", &["peek", "demo.txt", "1..2"]),
        "demo.txt@v1  1..2 (2/2 lines)\n1|external-one\n2|external-two\n"
    );
}

#[test]
fn committed_clean_buffer_stays_open_after_a_restart() {
    let repo = Repo::new("clean-buffer");
    repo.write("demo.txt", "alpha\nbeta\n");
    let staged = repo.exec("bot-a", &replace_line("demo.txt@v1", 2, "beta", &["BETA"]));
    assert_eq!(staged.status.code(), Some(0), "{}", text(&staged));
    assert_eq!(
        repo.ok("bot-a", &["commit"]),
        "COMMITTED 1 files: demo.txt\n"
    );

    repo.restart();
    assert_eq!(
        repo.ok("bot-a", &["status"]),
        format!(
            "root: {}  open: 1  dirty: 0  staged_tx: 0\n",
            repo.root_text()
        )
    );
    assert_eq!(
        repo.ok("bot-a", &["peek", "demo.txt", "1..2"]),
        "demo.txt@v2  1..2 (2/2 lines)\n1|alpha\n2|BETA\n"
    );
}

#[test]
fn peek_after_external_write_drops_the_stale_buffer() {
    let repo = stale_buffer_repo("stale-peek");
    assert_eq!(
        repo.ok("bot-a", &["peek", "demo.txt", "1..2"]),
        "demo.txt@v4  1..2 (2/2 lines)\n1|external-one\n2|external-two\n"
    );
    assert_stale_buffer_dropped(&repo);
}

#[test]
fn find_after_external_write_drops_the_stale_buffer() {
    let repo = stale_buffer_repo("stale-find");
    assert_eq!(
        repo.ok("bot-a", &["find", "external"]),
        "demo.txt@v4\n1:external-one\n2:external-two\n"
    );
    assert_stale_buffer_dropped(&repo);
}

#[test]
fn failed_exec_after_external_write_drops_the_stale_buffer() {
    let repo = stale_buffer_repo("stale-exec");
    // A commit prunes old versions, so this reports a conflict (exit 2), not STALE (exit 4).
    let out = repo.exec(
        "bot-a",
        &replace_line("demo.txt@v2", 1, "alpha", &["ALPHA"]),
    );
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    let out_text = text(&out);
    assert!(
        out_text.starts_with(
            "error: CONFLICT demo.txt@v4: version v2 is older than the buffer history"
        ),
        "{out_text}"
    );
    assert!(out_text.ends_with(NOTHING_STAGED_TAIL), "{out_text}");
    assert_stale_buffer_dropped(&repo);
}

#[test]
fn tx_dropped_by_the_log_cap_does_not_stay_staged() {
    let repo = Repo::new("log-cap");
    repo.write("a.txt", "start\n");
    repo.write("b.txt", "start\n");
    let oldest = repo.exec("bot-a", &append_x("a.txt"));
    assert_eq!(oldest.status.code(), Some(0), "{}", text(&oldest));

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

    repo.restart();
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
        Some(&replace_line("notes.txt@v1", 2, "two", &["TWO"])),
    );
    assert_eq!(upper.status.code(), Some(0), "{}", text(&upper));
    let bump = repo.run(
        "bob",
        &["exec", "--intent", "bump"],
        Some("sub {\n  file { src/a.rs }\n  target { all lines }\n  find { 1 }\n  with { 2 }\n  expect { 1 }\n}\n"),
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
        repo.ok("carol", &["log"]),
        "#2 [staged] bob (+1 -1) src/a.rs - bump\n#1 [staged] alice (+1 -1) notes.txt - upper two\n"
    );
    assert_eq!(
        repo.ok("carol", &["log", "--by", "alice"]),
        "#1 [staged] alice (+1 -1) notes.txt - upper two\n"
    );
    assert_eq!(
        repo.ok("carol", &["agents"]),
        "alice  tx:1 (staged:1)  +1 -1  files: notes.txt\nbob  tx:1 (staged:1)  +1 -1  files: src/a.rs\n"
    );
}

#[test]
fn diff_and_net_diff_output_on_a_fixed_fixture() {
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
    // The quickfix forms print the net diff per file.
    assert_eq!(
        repo.ok("carol", &["status", "--qf"]),
        "notes.txt:1:1: +1 -1 (1 tx, alice)\nsrc/a.rs:1:1: +1 -1 (1 tx, bob)\n"
    );
    assert_eq!(
        repo.ok("carol", &["diff", "--qf"]),
        "notes.txt:1:1: [+1 -1] (alice) @@ -1,5 +1,5 @@\nsrc/a.rs:1:1: [+1 -1] (bob) @@ -1,3 +1,3 @@\n"
    );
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
                let program = replace_line("notes.txt@v1", index, &anchor, &[&upper, &extra]);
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
