use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TestRepo {
    dir: PathBuf,
}

impl TestRepo {
    fn new(name: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tx-cli-int-{name}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp test repo");
        let repo = Self { dir };
        let init = repo.run(&["init"], None);
        assert_eq!(init.status.code(), Some(0), "tx init: {}", reply_str(&init));
        repo
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.dir.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(full, content).expect("write test file");
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).expect("read test file")
    }

    fn run(&self, args: &[&str], stdin_data: Option<&str>) -> Output {
        self.run_with_env(args, stdin_data, &[])
    }

    fn run_with_env(
        &self,
        args: &[&str],
        stdin_data: Option<&str>,
        envs: &[(&str, &str)],
    ) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tx"));
        cmd.arg("--root").arg(&self.dir).args(args);
        // A session name or actor from the calling shell would change whose edits a test sees.
        cmd.env_remove("TX_AGENT")
            .env_remove("CLAUDE_CODE_SESSION_ID");
        for (key, val) in envs {
            cmd.env(key, val);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        let mut child = cmd.spawn().expect("spawn tx binary");
        if let Some(payload) = stdin_data
            && let Some(mut child_in) = child.stdin.take()
        {
            child_in
                .write_all(payload.as_bytes())
                .expect("write stdin to tx");
        }
        child.wait_with_output().expect("wait for tx")
    }
}

impl Drop for TestRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The reply: stdout for exit 0 and 1, stderr for an error, exit 2 and up.
fn reply_str(out: &Output) -> String {
    let error = out.status.code().is_some_and(|code| code >= 2);
    String::from_utf8_lossy(if error { &out.stderr } else { &out.stdout }).into_owned()
}

/// A `replace` of one line with one or more new lines.
fn replace_line_program(file: &str, old: &str, new_lines: &[&str]) -> String {
    let new = new_lines.join("\n");
    format!(
        "replace(\n    file=\"{file}\",\n    old=r\"\"\"\n{old}\n\"\"\",\n    new=r\"\"\"\n{new}\n\"\"\",\n)\n"
    )
}

const TWO_FUNCTIONS: &str = "fn alpha() {\n    1\n}\n\nfn beta() {\n    2\n}\n";

const RETURN_20: &str = r#"replace(
    file="src/lib.rs",
    start=r"""
fn beta() {
""",
    end=r"""
}
""",
    new=r"""
fn beta() {
    20
}
""",
)
"#;

const RETURN_42: &str = r#"replace(
    file="src/lib.rs",
    old=r"""
    2
""",
    new=r"""
    42
""",
)
"#;

#[test]
fn end_to_end_find_peek_replace_diff_agents_undo_commit() {
    let repo = TestRepo::new("e2e");
    repo.write("src/lib.rs", TWO_FUNCTIONS);

    let find_out = repo.run(&["--agent", "alice", "find", "fn beta"], None);
    assert_eq!(find_out.status.code(), Some(0));
    assert_eq!(reply_str(&find_out), "src/lib.rs@v1\n5:fn beta() {\n");

    let peek_out = repo.run(&["--agent", "alice", "peek", "src/lib.rs", "brace:5"], None);
    assert_eq!(peek_out.status.code(), Some(0));
    assert!(reply_str(&peek_out).contains("fn beta()"));

    let rep_out = repo.run(
        &["--agent", "alice", "exec", "--intent", "return 20"],
        Some(RETURN_20),
    );
    assert_eq!(rep_out.status.code(), Some(0));
    assert!(reply_str(&rep_out).contains("OK tx#1"));
    assert!(repo.read("src/lib.rs").contains("    2\n"));

    let agents_out = repo.run(&["agents"], None);
    assert_eq!(agents_out.status.code(), Some(0));
    assert!(reply_str(&agents_out).contains("alice"));

    let undo_out = repo.run(&["--agent", "alice", "undo"], None);
    assert_eq!(undo_out.status.code(), Some(0));
    assert!(reply_str(&undo_out).contains("UNDONE tx#1"));

    let second_replace = repo.run(&["--agent", "alice", "exec"], Some(RETURN_42));
    assert_eq!(second_replace.status.code(), Some(0));
    let commit_out = repo.run(&["--agent", "alice", "commit"], None);
    assert_eq!(commit_out.status.code(), Some(0));
    assert!(repo.read("src/lib.rs").contains("    42\n"));
}

#[test]
fn find_takes_the_flags_that_agents_type() {
    let repo = TestRepo::new("find-flags");
    repo.write("a.py", "Alpha\nb.py@v7\nomega\n");
    repo.write("b.md", "alpha\n");

    let found = repo.run(&["find", "-i", "ALPHA", "-A1", "--glob", "!*.md"], None);
    assert_eq!(found.status.code(), Some(0));
    assert_eq!(reply_str(&found), "a.py@v1\n1:Alpha\n2|b.py@v7\n");

    // The line after the hit looks like a header, and the chain must not read it.
    let narrowed = repo.run(&["find", "-i", "PHA|EGA", "-"], Some(&reply_str(&found)));
    assert_eq!(reply_str(&narrowed), "a.py@v1\n1:Alpha\n3:omega\n");
}

#[test]
fn a_refused_read_flag_names_the_tx_way() {
    let repo = TestRepo::new("flag-hints");
    repo.write("a.py", "x\n");
    for (args, hint) in [
        (vec!["find", "-C", "2", "x"], "tx find PATTERN | tx peek -"),
        (vec!["find", "-n", "x"], "already has its line number"),
        (
            vec!["peek", "a.py", "--block", "brace:1"],
            "tx peek PATH brace:40",
        ),
        (vec!["peek", "a.py", "brce:1"], "a block such as brace:40"),
    ] {
        let out = repo.run(&args, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(hint), "{args:?}: {stderr}");
    }
}

#[test]
fn concurrent_stale_rebase_and_conflict_exit_code_4() {
    let repo = TestRepo::new("rebase");
    repo.write("notes.txt", "line1\nline2\nline3\nline4\nline5\n");

    let first = repo.run(
        &["--agent", "bot-a", "exec"],
        Some(&replace_line_program(
            "notes.txt",
            "line1",
            &["LINE1", "EXTRA"],
        )),
    );
    assert_eq!(first.status.code(), Some(0));

    let second = repo.run(
        &["--agent", "bot-b", "exec"],
        Some(&replace_line_program("notes.txt", "line5", &["LINE5"])),
    );
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        reply_str(&second),
        "OK tx#2 line 1: replace notes.txt@v3 6..6 (+1 -1)\n5|line4\n6|LINE5\n"
    );

    // A span does not quote its middle, so it meets the edit of bot-a.
    let span = r#"delete(
    file="notes.txt",
    start=r"""
EXTRA
""",
    end=r"""
line3
""",
)
"#;
    let conflict = repo.run(&["--agent", "bot-c", "exec"], Some(span));
    assert_eq!(conflict.status.code(), Some(4));
    let conflict_text = reply_str(&conflict);
    assert!(conflict_text.contains("CONFLICT"), "{conflict_text}");
    assert!(conflict_text.contains("EXTRA"), "{conflict_text}");
}

#[test]
fn external_disk_modification_returns_stale_exit_code_4() {
    let repo = TestRepo::new("stale");
    repo.write("config.toml", "port = 8080\n");

    let staged = repo.run(
        &["exec"],
        Some(&replace_line_program(
            "config.toml",
            "port = 8080",
            &["port = 9090"],
        )),
    );
    assert_eq!(staged.status.code(), Some(0));

    repo.write("config.toml", "port = 7070\n");

    let stale = repo.run(
        &["exec"],
        Some(&replace_line_program(
            "config.toml",
            "port = 9090",
            &["port = 9999"],
        )),
    );
    assert_eq!(stale.status.code(), Some(4));
    let text = reply_str(&stale);
    assert!(text.starts_with("error: STALE config.toml ("), "{text}");
    assert!(text.contains(" --> program:2\n"), "{text}");
    assert!(text.contains("^^^"), "{text}");
}

#[test]
fn a_file_changed_on_disk_after_a_read_refuses_a_span() {
    let repo = TestRepo::new("read-then-disk");
    repo.write("x.txt", "l1\nl2\nl3\n");
    assert_eq!(repo.run(&["peek", "x.txt"], None).status.code(), Some(0));
    repo.write("x.txt", "l1\nNEW\nl3\n");

    let span = r#"delete(
    file="x.txt",
    start=r"""
l1
""",
    end=r"""
l3
""",
)
"#;
    let stale = repo.run(&["exec"], Some(span));
    assert_eq!(stale.status.code(), Some(4), "{}", reply_str(&stale));
    let none = repo.run(&["commit", "--all"], None);
    assert!(
        reply_str(&none).contains("nothing to commit"),
        "{}",
        reply_str(&none)
    );
}

#[test]
fn insert_delete_move_and_env_vars() {
    let repo = TestRepo::new("ops");
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("b.txt", "header\n");

    let ins = repo.run_with_env(
        &["exec"],
        Some(
            r#"insert(
    file="a.txt",
    after=r"""
one
""",
    new=r"""
inserted
""",
)
"#,
        ),
        &[("TX_AGENT", "env-bot")],
    );
    assert_eq!(ins.status.code(), Some(0));

    let log_out = repo.run(&["log", "--by", "env-bot"], None);
    assert_eq!(log_out.status.code(), Some(0));
    assert!(reply_str(&log_out).contains("env-bot"));

    // The move names a line that env-bot added, so the mover reads it first.
    let read = repo.run(&["peek", "a.txt"], None);
    assert_eq!(read.status.code(), Some(0));

    let mov = repo.run(
        &["exec"],
        Some(
            r#"move(
    file="a.txt",
    old=r"""
inserted
""",
    to="b.txt",
    after=r"""
header
""",
)
"#,
        ),
    );
    assert_eq!(mov.status.code(), Some(0));

    let del = repo.run(
        &["exec"],
        Some(
            r#"delete(
    file="a.txt",
    old=r"""
three
""",
)
"#,
        ),
    );
    assert_eq!(del.status.code(), Some(0));

    // env-bot and the default actor both staged edits in a.txt.
    let commit = repo.run(&["commit", "--all"], None);
    assert_eq!(commit.status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\ntwo\n");
    assert_eq!(repo.read("b.txt"), "header\ninserted\n");
}

#[test]
fn edit_prints_terse_boundary_view_by_default() {
    let repo = TestRepo::new("terse");
    repo.write("a.txt", "one\ntwo\nthree\nfour\nfive\n");

    let replaced = repo.run(
        &["exec"],
        Some(
            r#"replace(
    file="a.txt",
    old=r"""
two
three
""",
    new=r"""
A
B
C
D
""",
)
"#,
        ),
    );
    assert_eq!(replaced.status.code(), Some(0));
    assert_eq!(
        reply_str(&replaced),
        "OK tx#1 line 1: replace a.txt@v2 2..5 (+4 -2)\n1|one\n2|A\n  ... (2 lines)\n5|D\n6|four\n"
    );

    let deleted = repo.run(
        &["exec"],
        Some(
            r#"delete(
    file="a.txt",
    old=r"""
A
B
C
D
""",
)
"#,
        ),
    );
    assert_eq!(deleted.status.code(), Some(0));
    let deleted_text = reply_str(&deleted);
    assert_eq!(
        deleted_text,
        "OK tx#2 line 1: delete a.txt@v3 at 2 (-4)\n1|one\n2|four\n"
    );
    assert!(!deleted_text.contains("--- a/"));
    assert!(!deleted_text.contains("-A"));

    let staged = repo.run(&["diff"], None);
    assert_eq!(staged.status.code(), Some(0));
    assert!(reply_str(&staged).contains("--- a/a.txt"));
}

#[test]
fn large_span_conflict_prints_capped_viewport() {
    let repo = TestRepo::new("cap");
    let mut content = String::new();
    for line_num in 1..=300 {
        let _ = writeln!(content, "row-{line_num:03};");
    }
    repo.write("big.txt", &content);

    let middle = repo.run(
        &["--agent", "bob", "exec"],
        Some(&replace_line_program("big.txt", "row-150;", &["ROW-150;"])),
    );
    assert_eq!(middle.status.code(), Some(0), "{}", reply_str(&middle));

    let span = r#"delete(
    file="big.txt",
    start=r"""
row-051;
""",
    end=r"""
row-250;
""",
)
"#;
    let conflict = repo.run(&["--agent", "alice", "exec"], Some(span));
    assert_eq!(conflict.status.code(), Some(4), "{}", reply_str(&conflict));
    let text = reply_str(&conflict);
    assert!(text.starts_with("error: CONFLICT big.txt@v2"), "{text}");
    assert!(
        text.contains("big.txt@v2  47..254 (14/300 lines)\n"),
        "{text}"
    );
    assert!(
        text.contains("53|row-053;\n  ... (194 lines)\n248|row-248;\n"),
        "{text}"
    );
    assert!(text.contains("254|row-254;\nhelp: "), "{text}");
}

const DIFF_REPLACE: &str = r#"replace(
    file="a.txt",
    old=r"""
two
""",
    new=r"""
TWO
""",
)
"#;

const DIFF_INSERT: &str = r#"insert(
    file="a.txt",
    after=r"""
one
""",
    new=r"""
new
""",
)
"#;

const DIFF_MOVE: &str = r#"move(
    file="a.txt",
    old=r"""
new
""",
    to="b.txt",
    after=r"""
header
""",
)
"#;

const DIFF_DELETE: &str = r#"delete(
    file="a.txt",
    old=r"""
three
""",
)
"#;

#[test]
fn diff_flag_prints_full_diff_for_every_edit_command() {
    let repo = TestRepo::new("diff-flag");
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("b.txt", "header\n");

    let replaced = repo.run(&["exec", "--diff"], Some(DIFF_REPLACE));
    assert_eq!(replaced.status.code(), Some(0));
    assert_eq!(
        reply_str(&replaced),
        "OK tx#1 line 1: replace a.txt@v2 2..2 (+1 -1)\n\
         --- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
    );

    let inserted = repo.run(&["exec", "--diff"], Some(DIFF_INSERT));
    assert_eq!(inserted.status.code(), Some(0));
    let inserted_text = reply_str(&inserted);
    assert!(
        inserted_text.contains("--- a/a.txt\n+++ b/a.txt\n"),
        "{inserted_text}"
    );
    assert!(inserted_text.contains("+new\n"), "{inserted_text}");
    assert!(!inserted_text.contains("2|new"), "{inserted_text}");

    let moved = repo.run(&["exec", "--diff"], Some(DIFF_MOVE));
    assert_eq!(moved.status.code(), Some(0));
    let moved_text = reply_str(&moved);
    assert!(moved_text.contains("-new\n"), "{moved_text}");
    assert!(
        moved_text.contains("--- a/b.txt\n+++ b/b.txt\n"),
        "{moved_text}"
    );
    assert!(moved_text.contains("+new\n"), "{moved_text}");

    let deleted = repo.run(&["exec", "--diff"], Some(DIFF_DELETE));
    assert_eq!(deleted.status.code(), Some(0));
    assert!(reply_str(&deleted).contains("-three\n"));
}

#[test]
fn exec_atomic_rollback_and_diff_by_actor() {
    let repo = TestRepo::new("atomic");
    repo.write("first.txt", "aaa\n");
    repo.write("second.txt", "bbb\n");

    let bad_program = r#"replace(
    file="first.txt",
    old=r"""
aaa
""",
    new=r"""
AAA
""",
)
replace(
    file="second.txt",
    old=r"""
WRONG
""",
    new=r"""
BBB
""",
)
"#;
    let failed = repo.run(&["exec"], Some(bad_program));
    assert_eq!(failed.status.code(), Some(3));

    let status_after_fail = repo.run(&["status"], None);
    assert!(reply_str(&status_after_fail).contains("staged_tx: 0"));

    let good_program = bad_program.replace("WRONG", "bbb");
    let ok = repo.run(
        &["--agent", "exporter", "exec", "--intent", "both files"],
        Some(&good_program),
    );
    assert_eq!(ok.status.code(), Some(0));

    let patch = repo.run(&["diff", "--by", "exporter"], None);
    assert_eq!(patch.status.code(), Some(0));
    let patch_text = reply_str(&patch);
    assert!(patch_text.contains("+AAA"));
    assert!(patch_text.contains("+BBB"));
}

#[test]
fn hook_guard_blocks_existing_files_only_when_enforced() {
    let repo = TestRepo::new("hook");
    repo.write("existing.txt", "hello\n");
    let existing = repo.dir.join("existing.txt");
    let missing = repo.dir.join("new_file.txt");

    let existing_payload = format!(
        r#"{{"tool_name":"Edit","tool_input":{{"file_path":"{}"}}}}"#,
        existing.display()
    );
    let missing_payload = format!(
        r#"{{"tool_name":"Write","tool_input":{{"file_path":"{}"}}}}"#,
        missing.display()
    );

    let disabled = repo.run(&["hook"], Some(&existing_payload));
    assert_eq!(disabled.status.code(), Some(0));

    let blocked = repo.run_with_env(&["hook"], Some(&existing_payload), &[("TX_ENFORCE", "1")]);
    assert_eq!(blocked.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("TX_ENFORCE=1"));

    let blocked_flag = repo.run(&["hook", "--enforce"], Some(&existing_payload));
    assert_eq!(blocked_flag.status.code(), Some(2));

    let allowed_new = repo.run_with_env(&["hook"], Some(&missing_payload), &[("TX_ENFORCE", "1")]);
    assert_eq!(allowed_new.status.code(), Some(0));
}

#[test]
fn find_groups_hits_by_file_and_peek_uses_bare_gutter() {
    let repo = TestRepo::new("find-grouped");
    repo.write("a.py", "def run():\n    value = 1\n    return value\n");
    repo.write("b.py", "value = 2\n");
    let long_line = format!("{}value{}\n", "a".repeat(400), "b".repeat(400));
    repo.write("c.txt", &long_line);

    let find_out = repo.run(&["find", "value"], None);
    assert_eq!(find_out.status.code(), Some(0));
    let clipped = format!("{}value{}", "a".repeat(40), "b".repeat(155));
    assert_eq!(
        reply_str(&find_out),
        format!(
            "a.py@v1\n2:    value = 1\n3:    return value\nb.py@v1\n1:value = 2\nc.txt@v1\n1:...{clipped}...\n"
        )
    );

    let capped = repo.run(&["find", "value", "--max", "1"], None);
    assert_eq!(
        reply_str(&capped),
        "a.py@v1\n2:    value = 1\n... (more matches truncated; pass --max to see more)\n"
    );

    let none = repo.run(&["find", "absent_token"], None);
    assert_eq!(reply_str(&none), "0 matches\n");

    let peek_out = repo.run(&["peek", "a.py", "2..3"], None);
    assert_eq!(
        reply_str(&peek_out),
        "a.py@v1  2..3 (2/3 lines)\n2|    value = 1\n3|    return value\n"
    );
}

#[test]
fn outline_folds_deeper_lines_and_opens_a_fold_at_a_line() {
    let repo = TestRepo::new("outline");
    repo.write(
        "a.py",
        "import os\n\nclass A:\n    x = 1\n    def run(self):\n        return 1\n\ndef main():\n    pass\n",
    );
    let out = repo.run(&["outline", "a.py"], None);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        reply_str(&out),
        "a.py@v1  outline (3/9 lines)\n1|import os\n3|class A:\n  ... (3 lines)\n8|def main():\n  ... (1 lines)\n"
    );

    let open = repo.run(&["outline", "a.py", "3"], None);
    assert_eq!(open.status.code(), Some(0));
    assert_eq!(
        reply_str(&open),
        "a.py@v1  outline 3..6 (3/4 lines)\n3|class A:\n4|    x = 1\n5|    def run(self):\n  ... (1 lines)\n"
    );

    let blank = repo.run(&["outline", "a.py", "2"], None);
    assert_eq!(blank.status.code(), Some(3));
}

#[test]
fn ls_lists_sorted_files_marks_staged_ones_and_exits_1_when_none() {
    let repo = TestRepo::new("ls");
    repo.write("c.txt", "c\n");
    repo.write("sub/b.py", "b\n");
    repo.write("a.py", "a\n");
    let all = repo.run(&["ls"], None);
    assert_eq!(all.status.code(), Some(0));
    assert_eq!(reply_str(&all), "a.py@v1\nc.txt@v1\nsub/b.py@v1\n");

    let py = repo.run(&["ls", "--match", "\\.py$"], None);
    assert_eq!(reply_str(&py), "a.py@v1\nsub/b.py@v1\n");
    let narrowed = repo.run(&["ls", "sub"], None);
    assert_eq!(reply_str(&narrowed), "sub/b.py@v1\n");
    let capped = repo.run(&["ls", "--max", "1"], None);
    assert_eq!(
        reply_str(&capped),
        "a.py@v1\n... 2 more files (pass --max or narrow the path)\n"
    );

    let edit = r#"replace(
    file="a.py",
    old=r"""
a
""",
    new=r"""
A
""",
)
"#;
    assert_eq!(repo.run(&["exec"], Some(edit)).status.code(), Some(0));
    let create = r#"create(
    file="new.txt",
    new=r"""
x
""",
)
"#;
    assert_eq!(repo.run(&["exec"], Some(create)).status.code(), Some(0));
    let staged = repo.run(&["ls"], None);
    assert_eq!(
        reply_str(&staged),
        "a.py@v2 dirty\nc.txt@v1\nnew.txt@v2 new\nsub/b.py@v1\n"
    );

    let none = repo.run(&["ls", "--match", "zulu"], None);
    assert_eq!(none.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&none.stdout), "0 files\n");
    let bad = repo.run(&["ls", "--match", "("], None);
    assert_eq!(bad.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&bad.stdout), "");
    assert_eq!(repo.run(&["ls", ".tx"], None).status.code(), Some(2));
}

#[test]
fn find_scans_many_files_in_order_and_stops_at_the_hit_limit() {
    let repo = TestRepo::new("find-wide");
    for index in 0..1300 {
        let text = if index == 0 { "hit\nhit\n" } else { "hit\n" };
        repo.write(&format!("f{index:04}.txt"), text);
    }
    let all = repo.run(&["find", "hit", "--max", "5000"], None);
    assert_eq!(all.status.code(), Some(0));
    let text = reply_str(&all);
    let headers: Vec<&str> = text.lines().filter(|line| line.contains("@v")).collect();
    assert_eq!(headers.len(), 1300);
    assert_eq!(headers[0], "f0000.txt@v1");
    assert_eq!(headers[1299], "f1299.txt@v1");
    assert_eq!(text.lines().count(), 1300 + 1301);

    let capped = repo.run(&["find", "hit", "--max", "3"], None);
    assert_eq!(
        reply_str(&capped),
        "f0000.txt@v1\n1:hit\n2:hit\nf0001.txt@v1\n1:hit\n... (more matches truncated; pass --max to see more)\n"
    );
    let one = repo.run(&["find", "hit", "--max", "1"], None);
    assert_eq!(
        reply_str(&one),
        "f0000.txt@v1\n1:hit\n... (more matches truncated; pass --max to see more)\n"
    );
    assert_eq!(repo.run(&["find", "zulu"], None).status.code(), Some(1));
}

#[test]
fn a_dash_path_reads_the_addresses_that_find_and_ls_print() {
    let repo = TestRepo::new("chain");
    let lines: Vec<String> = (1..=20).map(|number| format!("line {number}\n")).collect();
    let body = lines.concat();
    repo.write("a.txt", &body);
    repo.write("b.txt", "other\nline b\n");
    repo.write("c.txt", "nothing\n");

    let found = repo.run(&["find", "line (5|7|18)"], None);
    let peeked = repo.run(&["peek", "-"], Some(&reply_str(&found)));
    assert_eq!(peeked.status.code(), Some(0), "{}", reply_str(&peeked));
    let text = reply_str(&peeked);
    assert!(text.starts_with("a.txt@v1  2..10 "), "{text}");
    assert!(text.contains("a.txt@v1  15..20 "), "{text}");
    assert_eq!(text.matches("a.txt@v1").count(), 2, "{text}");

    let listed = repo.run(&["ls", "--match", "[ab]"], None);
    let narrowed = repo.run(&["find", "line b", "-"], Some(&reply_str(&listed)));
    assert_eq!(reply_str(&narrowed), "b.txt@v1\n2:line b\n");
    let outlined = repo.run(&["outline", "-"], Some(&reply_str(&listed)));
    assert_eq!(outlined.status.code(), Some(0));
    assert!(
        reply_str(&outlined).contains("b.txt@v1  outline"),
        "{}",
        reply_str(&outlined)
    );

    let none = repo.run(&["find", "zulu"], None);
    let empty = repo.run(&["peek", "-"], Some(&reply_str(&none)));
    assert_eq!(empty.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&empty.stdout), "0 addresses\n");
    let wrong = repo.run(&["peek", "-"], Some(&reply_str(&listed)));
    assert_eq!(wrong.status.code(), Some(2));
    let spanned = repo.run(&["peek", "-", "1..2"], Some(""));
    assert_eq!(spanned.status.code(), Some(2));
}

#[test]
fn a_peek_chain_prints_one_window_for_each_span_in_order() {
    let repo = TestRepo::new("chain-peek");
    let mut body = String::new();
    for number in 1..=20 {
        let _ = writeln!(body, "line {number}");
    }
    repo.write("a.txt", &body);
    repo.write("b.txt", "other\nline b\n");

    let found = repo.run(&["find", "line (3|18|b)"], None);
    let peeked = repo.run(&["peek", "-"], Some(&reply_str(&found)));
    assert_eq!(peeked.status.code(), Some(0));
    assert_eq!(
        reply_str(&peeked),
        "a.txt@v1  1..6 (6/20 lines)\n1|line 1\n2|line 2\n3|line 3\n4|line 4\n5|line 5\n6|line 6\n\
         a.txt@v1  15..20 (6/20 lines)\n15|line 15\n16|line 16\n17|line 17\n18|line 18\n19|line 19\n20|line 20\n\
         b.txt@v1  1..2 (2/2 lines)\n1|other\n2|line b\n"
    );
}

#[test]
fn an_outline_chain_prints_one_outline_for_each_file_in_order() {
    let repo = TestRepo::new("chain-outline");
    repo.write("a.txt", "one\ntwo\n");
    repo.write("b.txt", "other\n");

    let listed = repo.run(&["ls"], None);
    let outlined = repo.run(&["outline", "-"], Some(&reply_str(&listed)));
    assert_eq!(outlined.status.code(), Some(0));
    assert_eq!(
        reply_str(&outlined),
        "a.txt@v1  outline (2/2 lines)\n1|one\n2|two\nb.txt@v1  outline (1/1 lines)\n1|other\n"
    );
}

#[test]
fn a_failing_request_in_a_chain_keeps_the_earlier_replies_and_exits_non_zero() {
    let repo = TestRepo::new("chain-fail");
    repo.write("a.txt", "one\n");
    repo.write("b.txt", "two\n");

    let addresses = "a.txt@v1\n1:one\nmissing.txt@v1\n1:x\nb.txt@v1\n1:two\n";
    let peeked = repo.run(&["peek", "-"], Some(addresses));
    assert_eq!(peeked.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&peeked.stdout),
        "a.txt@v1  1..1 (1/1 lines)\n1|one\nb.txt@v1  1..1 (1/1 lines)\n1|two\n"
    );
    let stderr = String::from_utf8_lossy(&peeked.stderr);
    assert!(stderr.starts_with("cannot read missing.txt"), "{stderr}");
}

#[test]
fn find_exits_1_on_no_match_and_an_error_goes_to_stderr() {
    let repo = TestRepo::new("find-none");
    repo.write("a.txt", "alpha\n");
    let none = repo.run(&["find", "zulu"], None);
    assert_eq!(none.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&none.stdout), "0 matches\n");

    let bad = repo.run(&["find", "("], None);
    assert_eq!(bad.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&bad.stdout), "");
    assert!(
        reply_str(&bad).starts_with("invalid regex"),
        "{}",
        reply_str(&bad)
    );
}

#[test]
fn pattern_renames_across_three_files_in_one_transaction_and_commits() {
    let repo = TestRepo::new("pattern-rename");
    repo.write("src/a.rs", "fn old_name() {}\nlet x = old_name();\n");
    repo.write("src/b.rs", "use a::old_name;\n");
    repo.write("src/c.rs", "// old_name old_name\nkeep\n");

    let matches_out = repo.run(
        &["exec", "--intent", "rename"],
        Some(
            r#"replace(
    files=["src/a.rs", "src/b.rs", "src/c.rs"],
    find=r"""old_name""",
    new=r"""new_name""",
)
"#,
        ),
    );
    assert_eq!(matches_out.status.code(), Some(0));
    let text = reply_str(&matches_out);
    assert!(text.starts_with("OK tx#1 line 1: replace "), "{text}");
    assert!(
        text.contains("5 matches (src/a.rs 2, src/b.rs 1, src/c.rs 2)"),
        "{text}"
    );
    assert_eq!(repo.read("src/b.rs"), "use a::old_name;\n");

    let diff_out = reply_str(&repo.run(&["diff", "--tx", "1"], None));
    assert!(diff_out.contains("-use a::old_name;\n+use a::new_name;\n"));
    assert!(diff_out.contains("-// old_name old_name\n+// new_name new_name\n"));

    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(
        repo.read("src/a.rs"),
        "fn new_name() {}\nlet x = new_name();\n"
    );
    assert_eq!(repo.read("src/b.rs"), "use a::new_name;\n");
    assert_eq!(repo.read("src/c.rs"), "// new_name new_name\nkeep\n");
}

#[test]
fn pattern_capture_groups_diff_flag_and_undo() {
    let repo = TestRepo::new("pattern-groups");
    let original = "get_a()\r\nget_b(get_c())\r\nget_d()\r\nlast";
    repo.write("api.txt", original);

    let first = repo.run(
        &["exec"],
        Some(&replace_line_program(
            "api.txt",
            "get_a()",
            &["top", "get_a()"],
        )),
    );
    assert_eq!(first.status.code(), Some(0));

    let matches_out = repo.run(
        &["exec", "--diff"],
        Some(
            r#"replace(
    files=["api.txt"],
    find=r"""get_([bcd])""",
    new=r"""fetch_$1""",
)
"#,
        ),
    );
    assert_eq!(matches_out.status.code(), Some(0));
    let matches_text = reply_str(&matches_out);
    assert!(
        matches_text.starts_with("OK tx#2 line 1: replace api.txt@v3: 3 matches\n"),
        "{matches_text}"
    );
    assert!(
        matches_text
            .contains("-get_b(get_c())\r\n-get_d()\r\n+fetch_b(fetch_c())\r\n+fetch_d()\r\n"),
        "{matches_text}"
    );

    let hyphen = repo.run(
        &["exec"],
        Some(
            r#"replace(
    files=["api.txt"],
    find=r"""^last$""",
    new=r"""-end""",
)
"#,
        ),
    );
    assert_eq!(hyphen.status.code(), Some(0));
    let text = reply_str(&hyphen);
    assert!(text.starts_with("OK tx#3 line 1: replace "), "{text}");
    assert!(text.contains(": 1 match\n"), "{text}");

    for _ in 0..3 {
        assert_eq!(repo.run(&["undo"], None).status.code(), Some(0));
    }
    let retry = repo.run(
        &["exec"],
        Some(
            r#"replace(
    files=["api.txt"],
    find=r"""get_""",
    new=r"""fetch_""",
)
"#,
        ),
    );
    assert_eq!(retry.status.code(), Some(0));
    assert!(!reply_str(&retry).contains("fetch_"));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("api.txt"), original.replace("get_", "fetch_"));
}

#[test]
fn sqlite_persistence_survives_between_processes() {
    let repo = TestRepo::new("sqlite-restart");
    repo.write("a.txt", "one\ntwo\nthree\n");

    let peek = repo.run(&["--agent", "bot-a", "peek", "a.txt", "1..3"], None);
    assert_eq!(peek.status.code(), Some(0));

    let edit = repo.run(
        &["--agent", "bot-a", "exec", "--intent", "cap two"],
        Some(&replace_line_program("a.txt", "two", &["TWO"])),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    assert_eq!(repo.read("a.txt"), "one\ntwo\nthree\n");

    let status = reply_str(&repo.run(&["status"], None));
    assert!(status.contains("a.txt"), "{status}");
    assert!(status.contains("v2"), "{status}");

    let log = reply_str(&repo.run(&["log"], None));
    assert!(log.contains("#1"), "{log}");
    assert!(log.contains("bot-a"), "{log}");
    assert!(log.contains("cap two"), "{log}");

    let undo = repo.run(&["--agent", "bot-a", "undo", "1"], None);
    assert_eq!(undo.status.code(), Some(0), "{}", reply_str(&undo));

    let edit_again = repo.run(
        &["exec"],
        Some(&replace_line_program("a.txt", "two", &["SECOND"])),
    );
    assert_eq!(
        edit_again.status.code(),
        Some(0),
        "{}",
        reply_str(&edit_again)
    );
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\nSECOND\nthree\n");
}

fn stop_hook_payload(event_name: &str, root: &std::path::Path) -> String {
    serde_json::json!({
        "hook_event_name": event_name,
        "cwd": root.display().to_string(),
        "session_id": "test-session",
    })
    .to_string()
}

fn run_git(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run git command")
}

fn init_git_repo(repo: &TestRepo) {
    assert!(run_git(&repo.dir, &["init"]).status.success());
    assert!(
        run_git(&repo.dir, &["config", "user.name", "Test User"])
            .status
            .success()
    );
    assert!(
        run_git(&repo.dir, &["config", "user.email", "test@example.com"])
            .status
            .success()
    );
    assert!(run_git(&repo.dir, &["add", "."]).status.success());
    assert!(
        run_git(&repo.dir, &["commit", "-m", "initial"])
            .status
            .success()
    );
}

fn commit_then_start_session(repo: &TestRepo, path: &str) {
    let before = repo.run(&["exec"], Some(&replace_line_program(path, "a", &["A"])));
    assert_eq!(before.status.code(), Some(0), "{}", reply_str(&before));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    let session_start = serde_json::json!({
        "hook_event_name": "SessionStart",
        "session_id": "test-session",
        "cwd": repo.dir.display().to_string(),
    })
    .to_string();
    assert_eq!(
        repo.run(&["hook"], Some(&session_start)).status.code(),
        Some(0)
    );
}

#[test]
fn hook_stop_blocks_dirty_emits_summary_after_commit_and_allows_idle() {
    let repo = TestRepo::new("hook-stop");
    repo.write("old.txt", "a\nb\n");
    repo.write("notes.txt", "one\ntwo\nthree\n");
    let claude_payload = stop_hook_payload("Stop", &repo.dir);
    let cursor_payload = stop_hook_payload("stop", &repo.dir);

    // Nothing read or staged yet -> Allow (exit 0, empty stdout).
    for payload in [&claude_payload, &cursor_payload] {
        let out = repo.run(&["hook"], Some(payload));
        assert_eq!(out.status.code(), Some(0));
        assert!(reply_str(&out).is_empty(), "{}", reply_str(&out));
    }

    // A commit before the session starts stays out of the session summary.
    commit_then_start_session(&repo, "old.txt");

    // A read-only peek with no edits -> Allow.
    assert_eq!(
        repo.run(&["peek", "notes.txt", "1..3"], None).status.code(),
        Some(0)
    );
    for payload in [&claude_payload, &cursor_payload] {
        let out = repo.run(&["hook"], Some(payload));
        assert_eq!(out.status.code(), Some(0));
        assert!(reply_str(&out).is_empty(), "{}", reply_str(&out));
    }

    // Stage an edit in RAM -> both hooks block and name the dirty file.
    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("notes.txt", "two", &["TWO"])),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));

    let claude_dirty = repo.run(&["hook"], Some(&claude_payload));
    assert_eq!(claude_dirty.status.code(), Some(0));
    let claude_dirty_json: serde_json::Value =
        serde_json::from_str(&reply_str(&claude_dirty)).expect("valid claude block json");
    assert_eq!(claude_dirty_json["decision"].as_str(), Some("block"));
    let claude_reason = claude_dirty_json["reason"].as_str().unwrap_or("");
    assert!(claude_reason.contains("notes.txt"), "{claude_reason}");

    let cursor_dirty = repo.run(&["hook"], Some(&cursor_payload));
    assert_eq!(cursor_dirty.status.code(), Some(0));
    let cursor_dirty_json: serde_json::Value =
        serde_json::from_str(&reply_str(&cursor_dirty)).expect("valid cursor block json");
    let cursor_followup = cursor_dirty_json["followup_message"].as_str().unwrap_or("");
    assert!(cursor_followup.contains("notes.txt"), "{cursor_followup}");

    // Commit edits -> both hooks emit session summary with counts.
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));

    let claude_clean = repo.run(&["hook"], Some(&claude_payload));
    assert_eq!(claude_clean.status.code(), Some(0));
    let claude_clean_json: serde_json::Value =
        serde_json::from_str(&reply_str(&claude_clean)).expect("valid claude summary json");
    assert!(claude_clean_json.get("decision").is_none());
    let sys_msg = claude_clean_json["systemMessage"].as_str().unwrap_or("");
    assert!(sys_msg.contains("1 files modified"), "{sys_msg}");
    assert!(sys_msg.contains("+1/-1"), "{sys_msg}");
    assert!(sys_msg.contains("notes.txt"), "{sys_msg}");
    assert!(!sys_msg.contains("old.txt"), "{sys_msg}");

    let cursor_clean = repo.run(&["hook"], Some(&cursor_payload));
    assert_eq!(cursor_clean.status.code(), Some(0));
    let cursor_clean_json: serde_json::Value =
        serde_json::from_str(&reply_str(&cursor_clean)).expect("valid cursor summary json");
    assert!(cursor_clean_json.get("followup_message").is_none());
    let user_msg = cursor_clean_json["user_message"].as_str().unwrap_or("");
    assert!(user_msg.contains("1 files modified"), "{user_msg}");
    assert!(user_msg.contains("+1/-1"), "{user_msg}");
    assert!(user_msg.contains("notes.txt"), "{user_msg}");
}

#[test]
fn hook_stop_blocks_only_on_the_stopping_actors_staged_edits() {
    let repo = TestRepo::new("hook-stop-actor");
    repo.write("a.txt", "one\ntwo\nthree\n");
    let payload = stop_hook_payload("Stop", &repo.dir);
    assert_eq!(
        repo.run(&["peek", "a.txt", "1..3"], None).status.code(),
        Some(0)
    );
    let edit = repo.run_with_env(
        &["exec"],
        Some(&replace_line_program("a.txt", "two", &["TWO"])),
        &[("TX_AGENT", "bob")],
    );
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));

    // Another actor's staged file does not block alice.
    let alice = repo.run_with_env(&["hook"], Some(&payload), &[("TX_AGENT", "alice")]);
    assert_eq!(alice.status.code(), Some(0));
    assert!(reply_str(&alice).is_empty(), "{}", reply_str(&alice));

    // Only bob blocks. A caller without an actor is the default actor
    // `agent`, which staged nothing here.
    let bob = repo.run_with_env(&["hook"], Some(&payload), &[("TX_AGENT", "bob")]);
    assert!(reply_str(&bob).contains("a.txt"), "{}", reply_str(&bob));
    let anonymous = repo.run(&["hook"], Some(&payload));
    assert!(
        reply_str(&anonymous).is_empty(),
        "{}",
        reply_str(&anonymous)
    );
}

fn run_hook_without_root(cwd: &std::path::Path, payload: &str, envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tx"));
    cmd.arg("hook")
        .env_remove("TX_ROOT")
        .env_remove("TX_AGENT")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .current_dir(cwd);
    for (key, val) in envs {
        cmd.env(key, val);
    }
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn tx binary");
    child
        .stdin
        .take()
        .expect("child stdin")
        .write_all(payload.as_bytes())
        .expect("write stdin to tx");
    child.wait_with_output().expect("wait for tx")
}

#[test]
fn hook_from_subdirectory_finds_the_workspace() {
    let repo = TestRepo::new("hook-subdir");
    repo.write("top.txt", "one\ntwo\nthree\n");
    repo.write("sub/inner.txt", "x\n");
    let sub = repo.dir.join("sub");
    assert_eq!(
        repo.run(&["peek", "top.txt", "1..3"], None).status.code(),
        Some(0)
    );

    let edit_payload = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Edit",
        "tool_input": { "file_path": repo.dir.join("top.txt").display().to_string() },
        "cwd": sub.display().to_string(),
    })
    .to_string();
    let blocked = run_hook_without_root(&sub, &edit_payload, &[("TX_ENFORCE", "1")]);
    assert_eq!(blocked.status.code(), Some(2), "{}", reply_str(&blocked));

    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("top.txt", "two", &["TWO"])),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    let stop = run_hook_without_root(&sub, &stop_hook_payload("Stop", &sub), &[]);
    assert!(reply_str(&stop).contains("top.txt"), "{}", reply_str(&stop));
}

#[test]
fn top_help_has_no_stale_exit_wording() {
    let repo = TestRepo::new("help-stale-wording");
    let text = reply_str(&repo.run(&["--help"], None));
    assert!(!text.contains("conflict/mismatch"), "{text}");
    assert!(!text.contains("bad args"), "{text}");
}

#[test]
fn hook_stop_tells_an_actor_to_commit_only_its_own_files() {
    let repo = TestRepo::new("hook-stop-commit-paths");
    for name in ["a.txt", "b.txt", "c.txt"] {
        repo.write(name, "one\ntwo\nthree\n");
        let peek = repo.run(&["peek", name, "1..3"], None);
        assert_eq!(peek.status.code(), Some(0));
    }
    for (actor, name) in [("bob", "a.txt"), ("bob", "b.txt"), ("carol", "c.txt")] {
        let program = replace_line_program(name, "two", &["TWO"]);
        let edit = repo.run_with_env(&["exec"], Some(&program), &[("TX_AGENT", actor)]);
        assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    }
    let payload = stop_hook_payload("Stop", &repo.dir);

    let bob = repo.run_with_env(&["hook"], Some(&payload), &[("TX_AGENT", "bob")]);
    let bob_json: serde_json::Value = serde_json::from_str(&reply_str(&bob)).expect("block json");
    let reason = bob_json["reason"].as_str().unwrap_or("");
    assert!(reason.contains("`tx commit a.txt b.txt`"), "{reason}");
    assert!(!reason.contains("c.txt"), "{reason}");
}

#[test]
fn hook_stop_summary_names_only_the_stopping_actors_files() {
    let repo = TestRepo::new("hook-stop-summary-actor");
    repo.write("a.txt", "one\ntwo\nthree\n");
    assert_eq!(
        repo.run(&["peek", "a.txt", "1..3"], None).status.code(),
        Some(0)
    );
    let session = |event: &str| {
        serde_json::json!({
            "hook_event_name": event,
            "session_id": "summary-session",
            "cwd": repo.dir.display().to_string(),
        })
        .to_string()
    };
    let start = repo.run(&["hook"], Some(&session("SessionStart")));
    assert_eq!(start.status.code(), Some(0));

    let program = replace_line_program("a.txt", "two", &["TWO"]);
    let edit = repo.run_with_env(&["exec"], Some(&program), &[("TX_AGENT", "bob")]);
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));

    let stop = session("Stop");
    let alice = repo.run_with_env(&["hook"], Some(&stop), &[("TX_AGENT", "alice")]);
    assert!(reply_str(&alice).is_empty(), "{}", reply_str(&alice));
    let bob = repo.run_with_env(&["hook"], Some(&stop), &[("TX_AGENT", "bob")]);
    assert!(reply_str(&bob).contains("a.txt"), "{}", reply_str(&bob));
}

#[test]
fn reload_after_external_delete_of_dirty_file_unblocks_commit_and_survives_restart() {
    let repo = TestRepo::new("reload-deleted");
    repo.write("notes.txt", "alpha\nbeta\n");

    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("notes.txt", "beta", &["BETA"])),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));

    fs::remove_file(repo.dir.join("notes.txt")).expect("delete staged file on disk");

    let stale = repo.run(&["commit"], None);
    assert_eq!(stale.status.code(), Some(4), "{}", reply_str(&stale));
    assert!(reply_str(&stale).contains("STALE"), "{}", reply_str(&stale));

    let missing = repo.run(&["reload", "never_buffered.txt"], None);
    assert_eq!(missing.status.code(), Some(3), "{}", reply_str(&missing));

    let reloaded = repo.run(&["reload", "notes.txt"], None);
    assert_eq!(reloaded.status.code(), Some(0), "{}", reply_str(&reloaded));

    let status_json: serde_json::Value =
        serde_json::from_str(&reply_str(&repo.run(&["status", "--json"], None)))
            .expect("valid status json");
    let dirty_map = status_json["dirty_files"]
        .as_object()
        .expect("dirty_files object");
    assert!(
        dirty_map.is_empty(),
        "expected 0 dirty files: {dirty_map:?}"
    );

    let commit_ok = repo.run(&["commit"], None);
    assert_eq!(
        commit_ok.status.code(),
        Some(0),
        "{}",
        reply_str(&commit_ok)
    );

    // Verify clean state survives into the next process.
    let restarted_status: serde_json::Value =
        serde_json::from_str(&reply_str(&repo.run(&["status", "--json"], None)))
            .expect("valid restarted status json");
    let restarted_dirty = restarted_status["dirty_files"]
        .as_object()
        .expect("restarted dirty_files object");
    assert!(
        restarted_dirty.is_empty(),
        "expected 0 dirty files after restart: {restarted_dirty:?}"
    );
    let commit_after_restart = repo.run(&["commit"], None);
    assert_eq!(
        commit_after_restart.status.code(),
        Some(0),
        "{}",
        reply_str(&commit_after_restart)
    );
}

fn stage_sample_transactions(repo: &TestRepo) {
    let programs = [
        (
            "replace line",
            replace_line_program("alpha.txt", "two", &["TWO"]),
        ),
        (
            "insert line",
            r#"insert(
    file="alpha.txt",
    at="bottom",
    new=r"""
five
""",
)
"#
            .to_string(),
        ),
        (
            "delete line",
            r#"delete(
    file="alpha.txt",
    old=r"""
one
""",
)
"#
            .to_string(),
        ),
        (
            "substitute foo",
            r#"replace(
    files=["beta.txt"],
    find=r"""foo""",
    new=r"""baz""",
)
"#
            .to_string(),
        ),
        (
            "populate empty",
            r#"insert(
    file="empty.txt",
    at="top",
    new=r"""
hello
""",
)
"#
            .to_string(),
        ),
    ];
    for (intent, program) in &programs {
        let out = repo.run(&["exec", "--intent", intent], Some(program));
        assert_eq!(out.status.code(), Some(0), "{}", reply_str(&out));
    }
}

#[test]
fn diff_output_passes_git_apply() {
    let repo = TestRepo::new("diff-git-apply");
    repo.write("alpha.txt", "one\ntwo\nthree\nfour\n");
    repo.write("beta.txt", "foo = 1\nfoo = 2\nbar = 3\n");
    repo.write("empty.txt", "");
    init_git_repo(&repo);
    stage_sample_transactions(&repo);

    let diff = repo.run(&["diff"], None);
    assert_eq!(diff.status.code(), Some(0), "{}", reply_str(&diff));
    repo.write("staged.patch", &reply_str(&diff));

    let check = run_git(&repo.dir, &["apply", "--check", "staged.patch"]);
    assert!(
        check.status.success(),
        "git apply --check failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );
    let apply = run_git(&repo.dir, &["apply", "staged.patch"]);
    assert!(
        apply.status.success(),
        "git apply failed: {}",
        String::from_utf8_lossy(&apply.stderr)
    );

    assert_eq!(repo.read("alpha.txt"), "TWO\nthree\nfour\nfive\n");
    assert_eq!(repo.read("beta.txt"), "baz = 1\nbaz = 2\nbar = 3\n");
    assert_eq!(repo.read("empty.txt"), "hello\n");
}

#[cfg(unix)]
#[test]
fn the_diff_of_deleted_files_passes_git_apply() {
    use std::os::unix::fs::PermissionsExt as _;

    let repo = TestRepo::new("diff-deleted");
    let files = [
        ("text.txt", "one\ntwo\n"),
        ("open.txt", "no newline"),
        ("crlf.txt", "a\r\nb\r\n"),
        ("bom.txt", "\u{feff}x\n"),
        ("empty.txt", ""),
        ("run.sh", "echo\n"),
        ("empty.sh", ""),
        ("keep.txt", "one\n"),
    ];
    let renamed = [
        ("mv.txt", "sub/mv.txt", "a\r\nb"),
        ("init.py", "sub/init.py", ""),
    ];
    let mut program = String::new();
    for (path, to, content) in renamed {
        repo.write(path, content);
        program.push_str(&["rename_file(file=\"", path, "\", to=\"", to, "\")\n"].concat());
    }
    for (path, content) in files {
        repo.write(path, content);
        if ["run.sh", "empty.sh"].contains(&path) {
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(repo.dir.join(path), mode).expect("chmod");
        }
        if path != "keep.txt" {
            program.push_str(&["delete_file(\n    file=\"", path, "\",\n)\n"].concat());
        }
    }
    init_git_repo(&repo);
    let staged = repo.run(&["exec"], Some(&program));
    assert_eq!(staged.status.code(), Some(0), "{}", reply_str(&staged));
    let diff = repo.run(&["diff"], None);
    fs::write(repo.dir.join(".git/staged.patch"), reply_str(&diff)).expect("write patch");
    let apply = run_git(&repo.dir, &["apply", ".git/staged.patch"]);
    assert!(
        apply.status.success(),
        "git apply failed: {}",
        String::from_utf8_lossy(&apply.stderr)
    );
    for (path, _) in files {
        assert_eq!(repo.dir.join(path).exists(), path == "keep.txt", "{path}");
    }
    for (path, to, content) in renamed {
        assert!(!repo.dir.join(path).exists(), "{path}");
        assert_eq!(repo.read(to), content);
    }
}

const MOVE_AND_IMPORT_PROGRAM: &str = r#"move(
    file="pipeline.py",
    start=r"""
def parse_kv_pairs(text):
""",
    end=r"""
    return dict(part.split('=') for part in text.split(','))
""",
    to="parsers.py",
    at="bottom",
)
replace(
    files=["pipeline.py"],
    find=r"""^(from parsers import .*)$""",
    new=r"""$1, parse_kv_pairs""",
)
"#;

#[test]
fn exec_moves_function_and_fixes_import_then_commit_writes_exact_files() {
    let repo = TestRepo::new("exec-move-import");
    repo.write(
        "pipeline.py",
        "from parsers import parse_csv\n\
         \n\
         def parse_kv_pairs(text):\n\
         \x20   return dict(part.split('=') for part in text.split(','))\n\
         \n\
         def run(text):\n\
         \x20   return parse_kv_pairs(text)\n",
    );
    repo.write(
        "parsers.py",
        "import csv\n\
         \n\
         def parse_csv(text):\n\
         \x20   return list(csv.reader([text]))\n",
    );

    let out = repo.run(
        &["exec", "--intent", "move parser"],
        Some(MOVE_AND_IMPORT_PROGRAM),
    );
    assert_eq!(out.status.code(), Some(0), "{}", reply_str(&out));

    let diff = reply_str(&repo.run(&["diff"], None));
    assert!(diff.contains("+def parse_kv_pairs(text):"), "{diff}");
    assert!(
        diff.contains("+from parsers import parse_csv, parse_kv_pairs"),
        "{diff}"
    );

    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(
        repo.read("pipeline.py"),
        "from parsers import parse_csv, parse_kv_pairs\n\
         \n\
         \n\
         def run(text):\n\
         \x20   return parse_kv_pairs(text)\n"
    );
    assert_eq!(
        repo.read("parsers.py"),
        "import csv\n\
         \n\
         def parse_csv(text):\n\
         \x20   return list(csv.reader([text]))\n\
         def parse_kv_pairs(text):\n\
         \x20   return dict(part.split('=') for part in text.split(','))\n"
    );
}

#[test]
fn exec_stages_change_and_commit_writes_it() {
    let repo = TestRepo::new("exec-basic");
    repo.write("a.txt", "one\ntwo\nthree\n");

    let program = r#"replace(
    file="a.txt",
    old=r"""
two
""",
    new=r"""
TWO
""",
)
"#;
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(0), "{}", reply_str(&out));
    assert_eq!(repo.read("a.txt"), "one\ntwo\nthree\n");

    let diff = reply_str(&repo.run(&["diff"], None));
    assert!(diff.contains("-two\n+TWO\n"), "{diff}");

    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\nTWO\nthree\n");
}

#[test]
fn exec_broken_program_exits_3_with_line_message_and_stages_nothing() {
    let repo = TestRepo::new("exec-broken");
    repo.write("a.txt", "one\ntwo\n");

    let out = repo.run(
        &["exec"],
        Some(
            r#"replace(
    file="a.txt",
    target="Line",
)
"#,
        ),
    );
    assert_eq!(out.status.code(), Some(3));
    assert!(
        reply_str(&out).starts_with("error: "),
        "{}",
        reply_str(&out)
    );

    let missing = r#"delete(
    file="nope.txt",
    old=r"""
x
""",
)
"#;
    let out = repo.run(&["exec"], Some(missing));
    assert_eq!(out.status.code(), Some(3));
    let expected = [
        "error: file nope.txt does not exist",
        " --> program:2",
        "  |",
        "2 |     file=\"nope.txt\",",
        "  |     ^^^^^^^^^^^^^^^^",
        "note: a path is relative to the workspace root",
        "",
        "error: program rejected with 1 error; nothing staged",
        "",
    ]
    .join("\n");
    assert_eq!(reply_str(&out), expected);

    let status = reply_str(&repo.run(&["status"], None));
    assert!(status.contains("staged_tx: 0"), "{status}");
}

#[test]
fn exec_pattern_without_a_match_in_one_file_stages_nothing() {
    let repo = TestRepo::new("exec-pattern-no-match");
    repo.write("a.txt", "foo\n");
    repo.write("b.txt", "bar\n");

    let program = r#"replace(
    files=["a.txt", "b.txt"],
    find=r"""foo""",
    new=r"""baz""",
)
"#;
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(3), "{}", reply_str(&out));
    let text = reply_str(&out);
    assert!(text.contains("b.txt"), "{text}");

    let status = reply_str(&repo.run(&["status"], None));
    assert!(status.contains("staged_tx: 0"), "{status}");
}

#[test]
fn exec_undo_reverts_the_whole_program() {
    let repo = TestRepo::new("exec-undo");
    repo.write("a.txt", "one\ntwo\n");
    repo.write("b.txt", "red\ngreen\n");

    let program = r#"replace(
    file="a.txt",
    old=r"""
one
""",
    new=r"""
ONE
""",
)
delete(
    file="b.txt",
    old=r"""
green
""",
)
"#;
    assert_eq!(repo.run(&["exec"], Some(program)).status.code(), Some(0));
    let staged = reply_str(&repo.run(&["status"], None));
    assert!(staged.contains("staged_tx: 1"), "{staged}");

    assert_eq!(repo.run(&["undo"], None).status.code(), Some(0));
    let after = reply_str(&repo.run(&["status"], None));
    assert!(after.contains("staged_tx: 0"), "{after}");
    assert!(
        !after.contains("a.txt") && !after.contains("b.txt"),
        "{after}"
    );
    assert_eq!(repo.read("a.txt"), "one\ntwo\n");
    assert_eq!(repo.read("b.txt"), "red\ngreen\n");
}

#[test]
fn exec_help_prints_synopsis_and_top_help_lists_it() {
    let repo = TestRepo::new("exec-help");

    let out = repo.run(&["exec", "--help"], None);
    assert_eq!(out.status.code(), Some(0));
    let help = reply_str(&out);
    for form in [
        "  replace(file, old, new) ",
        "  delete(file, old) ",
        "  insert(file, after, new) ",
        "  move(file, old, after) ",
        "  move(file, old, to, after) ",
        "  replace(file, find, new) ",
        "  create(file, new) ",
        "  delete_file(file) ",
        "  rename_file(file, to) ",
        "\nTX\n",
    ] {
        assert!(help.contains(form), "{form}\n{help}");
    }
    assert!(help.contains("<<'TX'"), "{help}");
    assert!(!help.contains('\u{1b}'));
    let options = help.find("--intent").expect("options listed");
    let notation = help
        .find("A program is one or more calls")
        .expect("reference printed");
    assert!(options < notation, "{help}");

    let top = reply_str(&repo.run(&["--help"], None));
    assert!(top.contains("tx exec"), "{top}");
    assert!(
        top.contains(
            "Program calls: replace, delete, insert, move, create, delete_file, rename_file.\nSee tx exec --help, and tx help replace for more about one call.\n"
        ),
        "{top}"
    );
    assert!(!top.contains("A program is one or more calls"), "{top}");
}

#[test]
fn help_texts_list_every_exit_code() {
    let repo = TestRepo::new("help-exit-codes");
    let top = reply_str(&repo.run(&["--help"], None));
    let exec = reply_str(&repo.run(&["exec", "--help"], None));
    let top_line = "Exit codes: 0 ok, 1 no match, 2 usage error, 3 program failed, 4 conflict or stale, 5 I/O failure";
    assert!(top.contains(top_line), "{top}");
    let exec_line =
        "Exit codes: 0 staged, 2 usage error, 3 program failed, 4 conflict, 5 I/O failure.\n";
    assert!(exec.contains(exec_line), "{exec}");
}

#[test]
fn find_refuses_max_zero_as_a_usage_error() {
    let repo = TestRepo::new("find-max-zero");
    repo.write("a.txt", "fn one\n");
    let out = repo.run(&["find", "--max", "0", "fn", "a.txt"], None);
    assert_eq!(out.status.code(), Some(2), "{}", reply_str(&out));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--max"), "{stderr}");
}

#[test]
fn chained_read_waits_for_stdin_past_the_exec_timeout() {
    let repo = TestRepo::new("chain-slow-stdin");
    repo.write("a.txt", "one\ntwo\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_tx"))
        .arg("--root")
        .arg(&repo.dir)
        .args(["outline", "-"])
        .env_remove("TX_AGENT")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("TX_EXEC_STDIN_TIMEOUT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn tx binary");
    let mut stdin = child.stdin.take().expect("piped stdin");
    std::thread::sleep(std::time::Duration::from_secs(2));
    stdin.write_all(b"a.txt@v1\n").expect("write addresses");
    drop(stdin);
    let out = child.wait_with_output().expect("wait for tx");
    assert_eq!(out.status.code(), Some(0), "{}", reply_str(&out));
}

#[test]
fn removed_single_edit_subcommands_fail_as_unknown() {
    let repo = TestRepo::new("removed-cmds");
    repo.write("a.txt", "one\n");

    for name in ["replace", "insert", "delete", "move", "sub", "batch"] {
        let out = repo.run(&[name, "a.txt"], None);
        assert_eq!(out.status.code(), Some(2), "{name}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("unrecognized subcommand"),
            "{name}: {stderr}"
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "", "{name}");
    }

    let top = reply_str(&repo.run(&["--help"], None));
    assert!(!top.contains("batch"), "{top}");
    for name in ["replace", "insert", "delete", "move", "sub"] {
        assert!(!top.contains(&format!("tx {name} ")), "{name}: {top}");
    }
    assert_eq!(repo.read("a.txt"), "one\n");
}

#[test]
fn exec_with_two_failing_calls_prints_both_blocks_and_exits_3() {
    let repo = TestRepo::new("exec-two-failures");
    repo.write("a.txt", "one\ntwo\n");

    let program = r#"delete(
    file="a.txt",
    old=r"""
zulu
""",
)
delete(
    file="a.txt",
    old=r"""
yankee
""",
)
"#;
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(3), "{}", reply_str(&out));
    let text = reply_str(&out);
    let expected = [
        "error: `old` is not in a.txt",
        " --> program:3",
        "  |",
        "3 |     old=r\"\"\"",
        "  |     ^^^^^^^^",
        "help: copy whole lines from `tx peek`, without the number and the `|`",
        "",
        "error: `old` is not in a.txt",
        " --> program:9",
        "  |",
        "9 |     old=r\"\"\"",
        "  |     ^^^^^^^^",
        "help: copy whole lines from `tx peek`, without the number and the `|`",
        "",
        "error: program rejected with 2 errors; nothing staged",
        "",
    ]
    .join("\n");
    assert_eq!(text, expected);
    assert!(!text.contains('\u{1b}'), "{text}");

    let status = reply_str(&repo.run(&["status"], None));
    assert!(status.contains("staged_tx: 0"), "{status}");
}

#[test]
fn hook_stop_prefers_explicit_root_over_payload_cwd() {
    let repo = TestRepo::new("hook-stop-root");
    repo.write("notes.txt", "one\ntwo\nthree\n");
    repo.write("sub/keep.txt", "x\n");
    assert_eq!(
        repo.run(&["peek", "notes.txt", "1..3"], None).status.code(),
        Some(0)
    );
    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("notes.txt", "two", &["TWO"])),
    );
    assert_eq!(edit.status.code(), Some(0));

    // The harness runs the hook from a subdirectory; --root still names the workspace.
    let payload = stop_hook_payload("Stop", &repo.dir.join("sub"));
    let out = repo.run(&["hook"], Some(&payload));
    assert_eq!(out.status.code(), Some(0));
    assert!(
        reply_str(&out).contains(r#""decision":"block""#),
        "{}",
        reply_str(&out)
    );
}

#[test]
fn hook_guard_allows_edits_tx_cannot_make() {
    let repo = TestRepo::new("hook-refused");
    let outside = TestRepo::new("hook-outside");
    repo.write("ok.txt", "hello\n");
    repo.write("nb.ipynb", "{}\n");
    outside.write("far.txt", "hello\n");
    fs::write(repo.dir.join("bin.dat"), [0xff, 0xfe, 0x00]).expect("write binary file");
    let payload = |tool: &str, key: &str, path: &std::path::Path| {
        format!(
            r#"{{"tool_name":"{tool}","tool_input":{{"{key}":"{}"}}}}"#,
            path.display()
        )
    };
    let code = |body: String| {
        repo.run_with_env(&["hook"], Some(&body), &[("TX_ENFORCE", "1")])
            .status
            .code()
    };

    // tx can edit these, so the hook still blocks them.
    assert_eq!(
        code(payload("Edit", "file_path", &repo.dir.join("ok.txt"))),
        Some(2)
    );
    assert_eq!(
        code(payload(
            "NotebookEdit",
            "notebook_path",
            &repo.dir.join("nb.ipynb")
        )),
        Some(2)
    );
    // tx refuses these, so the hook lets the host edit them.
    assert_eq!(
        code(payload("Edit", "file_path", &outside.dir.join("far.txt"))),
        Some(0)
    );
    assert_eq!(
        code(payload("Edit", "file_path", &repo.dir.join("bin.dat"))),
        Some(0)
    );
    assert_eq!(
        code(payload(
            "NotebookEdit",
            "notebook_path",
            &repo.dir.join("new.ipynb")
        )),
        Some(0)
    );
}

#[test]
fn hook_session_start_emits_context_without_enforce() {
    let repo = TestRepo::new("hook-session-start");
    let claude_payload = serde_json::json!({
        "hook_event_name": "SessionStart",
        "source": "startup",
        "cwd": repo.dir.display().to_string(),
    })
    .to_string();
    let claude_out = repo.run(&["hook"], Some(&claude_payload));
    assert!(claude_out.status.success());
    let claude_json: serde_json::Value =
        serde_json::from_slice(&claude_out.stdout).expect("valid claude session start json");
    assert_eq!(
        claude_json["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    let claude_context = claude_json["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext string");
    assert!(claude_context.contains("tx exec"));
    assert!(claude_context.contains("worktree"));

    let cursor_payload = serde_json::json!({
        "hook_event_name": "sessionStart",
        "cwd": repo.dir.display().to_string(),
    })
    .to_string();
    let cursor_out = repo.run(&["hook"], Some(&cursor_payload));
    assert!(cursor_out.status.success());
    let cursor_json: serde_json::Value =
        serde_json::from_slice(&cursor_out.stdout).expect("valid cursor session start json");
    let cursor_context = cursor_json["additional_context"]
        .as_str()
        .expect("additional_context string");
    assert!(cursor_context.contains("tx exec"));
}

#[test]
fn commit_refuses_another_actors_staged_edits_unless_all() {
    let repo = TestRepo::new("commit-all");
    repo.write("a.txt", "one\ntwo\nthree\n");
    assert_eq!(
        repo.run(&["peek", "a.txt", "1..3"], None).status.code(),
        Some(0)
    );
    for (actor, anchor, text) in [("bob", "two", "TWO"), ("alice", "three", "THREE")] {
        let program = replace_line_program("a.txt", anchor, &[text]);
        let edit = repo.run_with_env(&["exec"], Some(&program), &[("TX_AGENT", actor)]);
        assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    }

    let refused = repo.run_with_env(&["commit", "a.txt"], None, &[("TX_AGENT", "alice")]);
    assert_eq!(refused.status.code(), Some(3), "{}", reply_str(&refused));
    assert!(
        reply_str(&refused).contains("by bob"),
        "{}",
        reply_str(&refused)
    );
    assert_eq!(repo.read("a.txt"), "one\ntwo\nthree\n");

    let all = repo.run_with_env(
        &["commit", "--all", "a.txt"],
        None,
        &[("TX_AGENT", "alice")],
    );
    assert_eq!(all.status.code(), Some(0), "{}", reply_str(&all));
    assert_eq!(repo.read("a.txt"), "one\nTWO\nTHREE\n");
}

#[test]
fn a_host_session_without_tx_agent_gets_its_own_actor() {
    let repo = TestRepo::new("session-actor");
    repo.write("a.txt", "one\ntwo\nthree\n");
    assert_eq!(
        repo.run(&["peek", "a.txt", "1..3"], None).status.code(),
        Some(0)
    );
    let session = [(
        "CLAUDE_CODE_SESSION_ID",
        "c017233c-8184-4a30-88c9-0b52206423e1",
    )];
    let program = replace_line_program("a.txt", "two", &["TWO"]);
    let edit = repo.run_with_env(&["exec"], Some(&program), &session);
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    let log = repo.run(&["log"], None);
    assert!(
        reply_str(&log).contains("session-c017233c"),
        "{}",
        reply_str(&log)
    );

    // The Stop check counts only the edits of its own session.
    let payload = stop_hook_payload("Stop", &repo.dir);
    let own = repo.run_with_env(&["hook"], Some(&payload), &session);
    assert!(reply_str(&own).contains("a.txt"), "{}", reply_str(&own));
    let other = repo.run_with_env(
        &["hook"],
        Some(&payload),
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "ffff0000-0000-0000-0000-000000000000",
        )],
    );
    assert!(reply_str(&other).is_empty(), "{}", reply_str(&other));
    let unnamed = repo.run(&["hook"], Some(&payload));
    assert!(reply_str(&unnamed).is_empty(), "{}", reply_str(&unnamed));
}

#[test]
fn exec_writes_a_new_line_that_looks_like_a_call() {
    let repo = TestRepo::new("exec-call-line");
    repo.write("a.txt", "one\ntwo\nthree\n");

    let program = r#"replace(
    file="a.txt",
    old=r"""
two
""",
    new=r"""
stage()
""",
)
"#;
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(0), "{}", reply_str(&out));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\nstage()\nthree\n");
}

#[test]
fn exec_errors_when_stdin_never_closes() {
    let repo = TestRepo::new("exec-stdin-timeout");
    let mut child = Command::new(env!("CARGO_BIN_EXE_tx"))
        .arg("--root")
        .arg(&repo.dir)
        .arg("exec")
        .env_remove("TX_AGENT")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("TX_EXEC_STDIN_TIMEOUT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn tx binary");
    // Hold stdin open, as a script that forgot the heredoc does.
    let _stdin = child.stdin.take();
    let out = child.wait_with_output().expect("wait for tx");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("no program on stdin"), "{stderr}");
}

#[test]
fn cli_commands_run_in_process() {
    let repo = TestRepo::new("in-process");
    repo.write("a.txt", "one\ntwo\nthree\n");
    let program = replace_line_program("a.txt", "two", &["TWO"]);
    assert_eq!(
        repo.run(&["peek", "a.txt", "1..3"], None).status.code(),
        Some(0)
    );
    let edit = repo.run(&["exec"], Some(&program));
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    for args in [
        &["status"][..],
        &["log"],
        &["diff"],
        &["agents"],
        &["undo"],
        &["reload"],
    ] {
        let out = repo.run(args, None);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", reply_str(&out));
    }
    let stop = repo.run(&["hook"], Some(&stop_hook_payload("Stop", &repo.dir)));
    assert_eq!(stop.status.code(), Some(0), "{}", reply_str(&stop));
    let edit = repo.run(&["exec"], Some(&program));
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\nTWO\nthree\n");
}

#[test]
fn commands_refuse_paths_inside_the_state_directory() {
    let repo = TestRepo::new("state-dir");
    let program = r#"insert(
    file=".tx/.gitignore",
    at="bottom",
    new=r"""
x
""",
)
"#;
    let runs: [(&[&str], Option<&str>); 4] = [
        (&["peek", ".tx/.gitignore"], None),
        (&["find", "x", ".tx"], None),
        (&["exec"], Some(program)),
        (&["commit", ".tx/.gitignore"], None),
    ];
    for (args, stdin) in runs {
        let out = repo.run(args, stdin);
        let text = reply_str(&out);
        assert_eq!(
            out.status.code(),
            Some(if args == ["exec"] { 3 } else { 2 }),
            "{args:?}: {text}"
        );
        assert!(text.contains("inside .tx/"), "{args:?}: {text}");
    }
    assert_eq!(repo.read(".tx/.gitignore"), "*\n");
}

#[test]
fn a_closed_stdout_pipe_ends_quietly_without_a_panic() {
    let repo = TestRepo::new("broken-pipe");
    let body = "line\n".repeat(30_000);
    repo.write("big.txt", &body);
    let mut child = Command::new(env!("CARGO_BIN_EXE_tx"))
        .arg("--root")
        .arg(&repo.dir)
        .args(["peek", "big.txt", "1..30000"])
        .env_remove("TX_AGENT")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn tx binary");
    // The reply is far larger than the pipe buffer, so tx is still writing when we close.
    let mut first_line = String::new();
    let stdout = child.stdout.take().expect("child stdout");
    BufReader::new(stdout)
        .read_line(&mut first_line)
        .expect("read first line");
    assert!(first_line.starts_with("big.txt@v"), "{first_line}");
    let out = child.wait_with_output().expect("wait for tx");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
}

#[test]
fn session_start_hook_is_silent_outside_a_workspace() {
    let bare = std::env::temp_dir().join(format!("tx-cli-no-ws-{}", std::process::id()));
    fs::create_dir_all(&bare).expect("create bare directory");
    let payload = serde_json::json!({
        "hook_event_name": "SessionStart",
        "cwd": bare.display().to_string(),
    })
    .to_string();
    let silent = run_hook_without_root(&bare, &payload, &[]);
    let _ = fs::remove_dir_all(&bare);
    assert_eq!(silent.status.code(), Some(0));
    assert_eq!(reply_str(&silent), "");

    let repo = TestRepo::new("hook-session-start-ws");
    let payload = serde_json::json!({
        "hook_event_name": "SessionStart",
        "cwd": repo.dir.display().to_string(),
    })
    .to_string();
    let announced = repo.run(&["hook"], Some(&payload));
    assert_eq!(announced.status.code(), Some(0));
    assert!(reply_str(&announced).contains("This workspace uses tx"));
}

#[test]
fn exec_refused_program_names_the_line_and_what_to_write() {
    let repo = TestRepo::new("exec-refused-help");
    repo.write("a.txt", "one\ntwo\ntwo\n");

    let program = r#"delete(
    file="a.txt",
    old=r"""
two
""",
)
"#;
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(3), "{}", reply_str(&out));
    let text = reply_str(&out);
    assert!(
        text.starts_with("error: `old` is in 2 places of a.txt: lines 2, 3\n --> program:3\n"),
        "{text}"
    );
    assert!(
        text.contains("help: use `replace`: quote a neighbour line in `old` too"),
        "{text}"
    );
}

#[test]
fn exec_span_over_another_actors_edit_conflicts_with_exit_4() {
    let repo = TestRepo::new("span-conflict");
    repo.write("a.txt", "one\ntwo\nthree\n");
    let read = repo.run_with_env(&["peek", "a.txt"], None, &[("TX_AGENT", "alice")]);
    assert_eq!(read.status.code(), Some(0));
    let program = replace_line_program("a.txt", "two", &["TWO"]);
    let edit = repo.run_with_env(&["exec"], Some(&program), &[("TX_AGENT", "bob")]);
    assert_eq!(edit.status.code(), Some(0), "{}", reply_str(&edit));

    let span = r#"delete(
    file="a.txt",
    start=r"""
one
""",
    end=r"""
three
""",
)
"#;
    let out = repo.run_with_env(&["exec"], Some(span), &[("TX_AGENT", "alice")]);
    assert_eq!(out.status.code(), Some(4), "{}", reply_str(&out));
    assert!(
        reply_str(&out).starts_with("error: CONFLICT a.txt"),
        "{}",
        reply_str(&out)
    );
}

#[test]
fn exec_heredoc_with_triple_quotes_in_the_code_writes_exact_bytes() {
    let repo = TestRepo::new("heredoc-quotes");
    repo.write("a.py", "x = 1\n");

    let script = r#""$TX" --root . exec <<'TX' && "$TX" --root . commit
replace(
    file="a.py",
    old=r"""
x = 1
""",
    new=r"""
x = """
$HOME \d '''
"""
""",
)
TX
"#;
    let out = Command::new("sh")
        .args(["-c", script])
        .current_dir(&repo.dir)
        .env("TX", env!("CARGO_BIN_EXE_tx"))
        .env_remove("TX_AGENT")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .output()
        .expect("run sh");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(repo.read("a.py"), "x = \"\"\"\n$HOME \\d '''\n\"\"\"\n");
}
