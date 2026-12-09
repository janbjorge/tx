use std::fmt::Write as _;
use std::fs;
use std::io::Write;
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
        Self { dir }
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
        let _ = Command::new(env!("CARGO_BIN_EXE_tx"))
            .arg("--root")
            .arg(&self.dir)
            .arg("shutdown")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn end_to_end_find_peek_replace_diff_agents_undo_commit() {
    let repo = TestRepo::new("e2e");
    repo.write(
        "src/lib.rs",
        "fn alpha() {\n    1\n}\n\nfn beta() {\n    2\n}\n",
    );

    let find_out = repo.run(&["--agent", "alice", "find", "fn beta"], None);
    assert_eq!(find_out.status.code(), Some(0));
    assert_eq!(stdout_str(&find_out), "src/lib.rs@v1\n5:fn beta() {\n");

    let peek_out = repo.run(
        &[
            "--agent",
            "alice",
            "peek",
            "src/lib.rs",
            "--block",
            "brace:5",
        ],
        None,
    );
    assert_eq!(peek_out.status.code(), Some(0));
    assert!(stdout_str(&peek_out).contains("fn beta()"));

    let rep_out = repo.run(
        &[
            "--agent",
            "alice",
            "replace",
            "src/lib.rs@v1",
            "--block",
            "brace:5",
            "--match",
            "fn beta",
            "--intent",
            "return 20",
        ],
        Some("fn beta() {\n    20\n}\n"),
    );
    assert_eq!(rep_out.status.code(), Some(0));
    assert!(stdout_str(&rep_out).contains("OK tx#1"));
    assert!(repo.read("src/lib.rs").contains("    2\n"));

    let agents_out = repo.run(&["agents"], None);
    assert_eq!(agents_out.status.code(), Some(0));
    assert!(stdout_str(&agents_out).contains("alice"));

    let undo_out = repo.run(&["undo"], None);
    assert_eq!(undo_out.status.code(), Some(0));
    assert!(stdout_str(&undo_out).contains("REVERTED tx#1"));

    let second_replace = repo.run(
        &[
            "--agent",
            "alice",
            "replace",
            "src/lib.rs@v3",
            "6",
            "--start",
            "2",
        ],
        Some("    42\n"),
    );
    assert_eq!(second_replace.status.code(), Some(0));

    let commit_out = repo.run(&["commit"], None);
    assert_eq!(commit_out.status.code(), Some(0));
    assert!(repo.read("src/lib.rs").contains("    42\n"));
}

#[test]
fn concurrent_stale_rebase_and_conflict_exit_code_2() {
    let repo = TestRepo::new("rebase");
    repo.write("notes.txt", "line1\nline2\nline3\nline4\nline5\n");

    let first = repo.run(
        &[
            "--agent",
            "bot-a",
            "replace",
            "notes.txt@v1",
            "1",
            "--start",
            "line1",
        ],
        Some("LINE1\nEXTRA\n"),
    );
    assert_eq!(first.status.code(), Some(0));

    let second = repo.run(
        &[
            "--agent",
            "bot-b",
            "replace",
            "notes.txt@v1",
            "5",
            "--start",
            "line5",
        ],
        Some("LINE5\n"),
    );
    assert_eq!(second.status.code(), Some(0));
    assert!(stdout_str(&second).contains("rebased +1"));

    let conflict = repo.run(
        &[
            "--agent",
            "bot-c",
            "replace",
            "notes.txt@v1",
            "1",
            "--start",
            "line1",
        ],
        Some("CLASH\n"),
    );
    assert_eq!(conflict.status.code(), Some(2));
    let conflict_text = stdout_str(&conflict);
    assert!(conflict_text.contains("CONFLICT"));
    assert!(conflict_text.contains("LINE1"));
}

#[test]
fn external_disk_modification_returns_stale_exit_code_4() {
    let repo = TestRepo::new("stale");
    repo.write("config.toml", "port = 8080\n");

    let staged = repo.run(
        &["replace", "config.toml@v1", "1", "--start", "port"],
        Some("port = 9090\n"),
    );
    assert_eq!(staged.status.code(), Some(0));

    repo.write("config.toml", "port = 7070\n");

    let stale = repo.run(
        &["replace", "config.toml@v2", "1", "--start", "port"],
        Some("port = 9999\n"),
    );
    assert_eq!(stale.status.code(), Some(4));
    assert!(stdout_str(&stale).contains("STALE"));
}

#[test]
fn insert_delete_move_and_env_vars() {
    let repo = TestRepo::new("ops");
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("b.txt", "header\n");

    let ins = repo.run_with_env(
        &["insert", "a.txt@v1", "after:1", "--match", "one", "--raw"],
        Some("inserted\n"),
        &[("TX_AGENT", "env-bot")],
    );
    assert_eq!(ins.status.code(), Some(0));

    let log_out = repo.run(&["log", "--by", "env-bot"], None);
    assert_eq!(log_out.status.code(), Some(0));
    assert!(stdout_str(&log_out).contains("env-bot"));

    let mov = repo.run(
        &[
            "move",
            "a.txt@v2",
            "2",
            "--start",
            "inserted",
            "--to",
            "b.txt@v1",
            "--to-pos",
            "after:1",
            "--to-match",
            "header",
        ],
        None,
    );
    assert_eq!(mov.status.code(), Some(0));

    let del = repo.run(&["delete", "a.txt@v3", "3", "--start", "three"], None);
    assert_eq!(del.status.code(), Some(0));

    let commit = repo.run(&["commit"], None);
    assert_eq!(commit.status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\ntwo\n");
    assert_eq!(repo.read("b.txt"), "header\ninserted\n");
}

#[test]
fn edit_prints_terse_boundary_view_by_default() {
    let repo = TestRepo::new("terse");
    repo.write("a.txt", "one\ntwo\nthree\nfour\nfive\n");

    let replaced = repo.run(
        &["replace", "a.txt@v1", "2..3", "--start", "two"],
        Some("A\nB\nC\nD\n"),
    );
    assert_eq!(replaced.status.code(), Some(0));
    assert_eq!(
        stdout_str(&replaced),
        "OK tx#1 a.txt@v2 2..5 (+4 -2, rebased +0)\n1|one\n2|A\n  ... (2 lines)\n5|D\n6|four\n"
    );

    let deleted = repo.run(&["delete", "a.txt@v2", "2..5", "--start", "A"], None);
    assert_eq!(deleted.status.code(), Some(0));
    let deleted_text = stdout_str(&deleted);
    assert_eq!(
        deleted_text,
        "OK tx#2 a.txt@v3 at 2 (deleted, +0 -4, rebased +0)\n1|one\n2|four\n"
    );
    assert!(!deleted_text.contains("--- a/"));
    assert!(!deleted_text.contains("-A"));

    let staged = repo.run(&["diff"], None);
    assert_eq!(staged.status.code(), Some(0));
    assert!(stdout_str(&staged).contains("--- a/a.txt"));
}

#[test]
fn near_miss_anchor_snaps_and_far_anchor_conflicts() {
    let repo = TestRepo::new("snap");
    repo.write("a.txt", "one\ntwo\nthree\nfour\nfive\nsix\nseven\n");

    let snapped = repo.run(
        &["replace", "a.txt@v1", "3..4", "--start", "two"],
        Some("NEW\n"),
    );
    assert_eq!(snapped.status.code(), Some(0));
    assert_eq!(
        stdout_str(&snapped),
        "OK tx#1 a.txt@v2 2..2 (+1 -3, rebased +0) snapped start 3->2\n1|one\n2|NEW\n3|five\n"
    );

    let inserted = repo.run(
        &[
            "--agent", "bot", "insert", "a.txt@v2", "after:3", "--match", "six", "--raw",
        ],
        Some("X\n"),
    );
    assert_eq!(inserted.status.code(), Some(0));
    assert_eq!(
        stdout_str(&inserted),
        "OK tx#2 a.txt@v3 5..5 (inserted, +1 -0, rebased +0) snapped anchor 3->4\n\
         4|six\n5|X\n6|seven\n"
    );

    let far = repo.run(
        &["replace", "a.txt@v3", "5", "--start", "one"],
        Some("FAR\n"),
    );
    assert_eq!(far.status.code(), Some(2));
    assert_eq!(
        stdout_str(&far),
        "CONFLICT a.txt@v3 (tx#2 bot): checksum mismatch at line 5: expected \"one\"\n\
         a.txt@v3  1..6 (6/6 lines)\n1|one\n2|NEW\n3|five\n4|six\n5|X\n6|seven\n"
    );
}

#[test]
fn large_span_conflict_prints_capped_viewport() {
    let repo = TestRepo::new("cap");
    let mut content = String::new();
    for line_num in 1..=300 {
        let _ = writeln!(content, "row-{line_num:03};");
    }
    repo.write("big.txt", &content);

    let conflict = repo.run(
        &["delete", "big.txt@v1", "51..250", "--start", "absent"],
        None,
    );
    assert_eq!(conflict.status.code(), Some(2));
    let text = stdout_str(&conflict);
    assert!(text.starts_with(
        "CONFLICT big.txt@v1: checksum mismatch at line 51: expected \"absent\"\n\
         big.txt@v1  47..55 (9/300 lines)\n47|row-047;\n"
    ));
    assert!(!text.contains("found"));

    let newer = repo.run(&["delete", "big.txt@v9", "51..250"], None);
    assert_eq!(newer.status.code(), Some(2));
    let newer_text = stdout_str(&newer);
    assert!(newer_text.contains("big.txt@v1  47..254 (14/300 lines)\n"));
    assert!(newer_text.contains("53|row-053;\n  ... (194 lines)\n248|row-248;\n"));
    assert!(newer_text.ends_with("254|row-254;\n"));
    assert_eq!(newer_text.lines().count(), 17);
}

#[test]
fn diff_flag_prints_full_diff_for_every_edit_command() {
    let repo = TestRepo::new("diff-flag");
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("b.txt", "header\n");

    let replaced = repo.run(
        &["replace", "a.txt@v1", "2", "--start", "two", "--diff"],
        Some("TWO\n"),
    );
    assert_eq!(replaced.status.code(), Some(0));
    assert_eq!(
        stdout_str(&replaced),
        "OK tx#1 a.txt@v2 2..2 (+1 -1, rebased +0)\n\
         --- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
    );

    let inserted = repo.run(
        &["insert", "a.txt@v2", "after:1", "--raw", "--diff"],
        Some("new\n"),
    );
    assert_eq!(inserted.status.code(), Some(0));
    let inserted_text = stdout_str(&inserted);
    assert!(inserted_text.starts_with("OK tx#2 a.txt@v3 2..2 (inserted, +1 -0, rebased +0)\n"));
    assert!(inserted_text.contains("--- a/a.txt\n+++ b/a.txt\n"));
    assert!(inserted_text.contains("+new\n"));
    assert!(!inserted_text.contains("2|new"));

    let moved = repo.run(
        &[
            "move", "a.txt@v3", "2", "--to", "b.txt@v1", "--to-pos", "after:1", "--diff",
        ],
        None,
    );
    assert_eq!(moved.status.code(), Some(0));
    let moved_text = stdout_str(&moved);
    assert!(moved_text.contains("-new\n"));
    assert!(moved_text.contains("--- a/b.txt\n+++ b/b.txt\n"));
    assert!(moved_text.contains("+new\n"));

    let deleted = repo.run(&["delete", "a.txt@v4", "3", "--diff"], None);
    assert_eq!(deleted.status.code(), Some(0));
    assert!(stdout_str(&deleted).contains("-three\n"));

    let batch = r#"{"ops":[
        {"op":"replace","path":"b.txt","version":2,"start":1,"end":1,"text":"HEADER\n"}
    ]}"#;
    let batched = repo.run(&["batch", "--diff"], Some(batch));
    assert_eq!(batched.status.code(), Some(0));
    assert!(stdout_str(&batched).contains("-header\n+HEADER\n"));
}

#[test]
fn batch_atomic_rollback_and_export_patch_and_tar() {
    let repo = TestRepo::new("batch");
    repo.write("first.txt", "aaa\n");
    repo.write("second.txt", "bbb\n");

    let bad_batch = r#"{"ops":[
        {"op":"replace","path":"first.txt","version":1,"start":1,"end":1,"start_match":"aaa","text":"AAA\n"},
        {"op":"replace","path":"second.txt","version":1,"start":1,"end":1,"start_match":"WRONG","text":"BBB\n"}
    ]}"#;
    let failed = repo.run(&["batch"], Some(bad_batch));
    assert_eq!(failed.status.code(), Some(2));

    let status_after_fail = repo.run(&["status"], None);
    assert!(stdout_str(&status_after_fail).contains("staged_tx: 0"));

    let good_batch = r#"{"ops":[
        {"op":"replace","path":"first.txt","version":1,"start":1,"end":1,"start_match":"aaa","text":"AAA\n"},
        {"op":"replace","path":"second.txt","version":1,"start":1,"end":1,"start_match":"bbb","text":"BBB\n"}
    ]}"#;
    let ok = repo.run(
        &["--agent", "batcher", "batch", "--intent", "both files"],
        Some(good_batch),
    );
    assert_eq!(ok.status.code(), Some(0));

    let patch = repo.run(&["export", "--patch", "--by", "batcher"], None);
    assert_eq!(patch.status.code(), Some(0));
    let patch_text = stdout_str(&patch);
    assert!(patch_text.contains("+AAA"));
    assert!(patch_text.contains("+BBB"));

    let tar_path = repo.dir.join("out.tar.gz");
    let tar_str = tar_path.to_str().expect("utf8 tar path");
    let tar_out = repo.run(&["export", "--tar", tar_str], None);
    assert_eq!(tar_out.status.code(), Some(0));
    assert!(tar_path.exists());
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
        stdout_str(&find_out),
        format!(
            "a.py@v1\n2:value = 1\n3:return value\nb.py@v1\n1:value = 2\nc.txt@v1\n1:...{clipped}...\n"
        )
    );

    let capped = repo.run(&["find", "value", "--max", "1"], None);
    assert_eq!(
        stdout_str(&capped),
        "a.py@v1\n2:value = 1\n... (more matches truncated; pass --max to see more)\n"
    );

    let none = repo.run(&["find", "absent_token"], None);
    assert_eq!(stdout_str(&none), "0 matches\n");

    let peek_out = repo.run(&["peek", "a.py", "2..3"], None);
    assert_eq!(
        stdout_str(&peek_out),
        "a.py@v1  2..3 (2/3 lines)\n2|    value = 1\n3|    return value\n"
    );
}

#[test]
fn daemon_survives_kill_of_spawning_process_group() {
    use std::os::unix::process::CommandExt;

    let repo = TestRepo::new("pgkill");
    repo.write("a.txt", "one\ntwo\nthree\n");

    // Emulate an agent tool runner: the client leads its own process group.
    let client = Command::new(env!("CARGO_BIN_EXE_tx"))
        .arg("--root")
        .arg(&repo.dir)
        .args(["peek", "a.txt", "1..2"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("spawn tx peek");
    let client_pid = client.id();
    let out = client.wait_with_output().expect("wait for tx peek");
    assert_eq!(out.status.code(), Some(0));

    // Tool runners kill the whole group when the call ends. With a detached
    // daemon the group is already empty, so a non-zero exit here is expected.
    let _ = Command::new("kill")
        .args(["-9", &format!("-{client_pid}")])
        .stderr(Stdio::null())
        .status();

    let stats = stats_json(&repo, &["stats", "--json"]);
    assert_eq!(
        stats.totals.peeks, 1,
        "daemon session metrics must outlive the spawning process group"
    );
}

fn stats_json(repo: &TestRepo, args: &[&str]) -> tx_domain::metrics::StatsSummary {
    let out = repo.run(args, None);
    assert_eq!(out.status.code(), Some(0));
    serde_json::from_str(&stdout_str(&out)).expect("valid stats json")
}

#[test]
fn stats_tracks_token_savings_actor_filter_and_reset() {
    let repo = TestRepo::new("stats");
    let big = (1..=100).fold(String::new(), |mut acc, i| {
        use std::fmt::Write as _;
        let _ = writeln!(
            acc,
            "line_{i:03}: padding text so full file bytes exceed narrow peek and edit spans"
        );
        acc
    });
    repo.write("src/big.rs", &big);

    let peek_alice = repo.run(&["--agent", "alice", "peek", "src/big.rs", "1..3"], None);
    assert_eq!(peek_alice.status.code(), Some(0));

    let rep_alice = repo.run(
        &[
            "--agent",
            "alice",
            "replace",
            "src/big.rs@v1",
            "2",
            "--start",
            "line_002",
        ],
        Some("line_002: updated\n"),
    );
    assert_eq!(rep_alice.status.code(), Some(0));

    let peek_bob = repo.run(&["--agent", "bob", "peek", "src/big.rs", "50..52"], None);
    assert_eq!(peek_bob.status.code(), Some(0));

    let stats_text = repo.run(&["stats"], None);
    assert_eq!(stats_text.status.code(), Some(0));
    let text = stdout_str(&stats_text);
    assert!(text.contains("tokens saved (est. bytes/4):"));
    assert!(text.contains("ops: 2 peeks, 0 finds, 1 edits"));
    assert!(text.contains("alice") && text.contains("bob"));

    let all = stats_json(&repo, &["stats", "--json"]);
    assert_eq!((all.totals.peeks, all.totals.edits), (2, 1));
    assert!(all.est_input_tokens_saved > 0 && all.est_output_tokens_saved > 0);
    assert_eq!(
        all.est_total_tokens_saved,
        all.est_input_tokens_saved + all.est_output_tokens_saved
    );
    assert!(all.by_actor.contains_key("alice") && all.by_actor.contains_key("bob"));

    let alice_text = repo.run(&["stats", "--by", "alice"], None);
    assert_eq!(alice_text.status.code(), Some(0));
    assert!(stdout_str(&alice_text).contains("ops: 1 peeks, 0 finds, 1 edits"));

    let alice = stats_json(&repo, &["stats", "--by", "alice", "--json"]);
    assert_eq!((alice.totals.peeks, alice.totals.edits), (1, 1));
    assert!(alice.est_input_tokens_saved > 0 && alice.est_output_tokens_saved > 0);
    assert_eq!(alice.by_actor.len(), 1);
    assert!(alice.by_actor.contains_key("alice") && !alice.by_actor.contains_key("bob"));

    let reset_out = repo.run(&["stats", "--reset"], None);
    assert_eq!(reset_out.status.code(), Some(0));
    assert!(stdout_str(&reset_out).contains("stats reset"));

    let zero = stats_json(&repo, &["stats", "--json"]);
    assert_eq!(
        (zero.totals.peeks, zero.totals.finds, zero.totals.edits),
        (0, 0, 0)
    );
    assert_eq!(
        (
            zero.est_input_tokens_saved,
            zero.est_output_tokens_saved,
            zero.est_total_tokens_saved
        ),
        (0, 0, 0)
    );
    assert!(zero.by_actor.is_empty());
}

#[test]
fn stats_reports_net_input_spent_bytes_and_rejected_edits() {
    let repo = TestRepo::new("stats-net");
    let mut big = String::new();
    for index in 1..=100 {
        use std::fmt::Write as _;
        let _ = writeln!(big, "line_{index:03}: padding text so the file is large");
    }
    repo.write("src/big.rs", &big);

    let first_peek = repo.run(&["peek", "src/big.rs", "1..3"], None);
    let second_peek = repo.run(&["peek", "src/big.rs", "40..45"], None);
    let find_out = repo.run(&["find", "line_050"], None);
    let edit_out = repo.run(
        &["replace", "src/big.rs@v1", "2", "--start", "line_002"],
        Some("line_002: updated\n"),
    );
    assert_eq!(edit_out.status.code(), Some(0));
    let rejected = repo.run(
        &["replace", "src/big.rs@v2", "90", "--start", "absent anchor"],
        Some("never applied\n"),
    );
    assert_eq!(rejected.status.code(), Some(2));
    let no_match = repo.run(&["sub", "absent_symbol", "other", "src/big.rs"], None);
    assert_eq!(no_match.status.code(), Some(2));

    let stats = stats_json(&repo, &["stats", "--json"]);
    let totals = &stats.totals;
    assert_eq!((totals.peeks, totals.finds, totals.edits), (2, 1, 1));
    assert_eq!(totals.rejected_edits, 2);
    assert_eq!(
        totals.input_bytes_saved,
        (big.len() - first_peek.stdout.len()) as u64
    );
    let spent = second_peek.stdout.len()
        + find_out.stdout.len()
        + edit_out.stdout.len()
        + rejected.stdout.len()
        + rejected.stderr.len()
        + no_match.stdout.len()
        + no_match.stderr.len();
    assert_eq!(totals.input_bytes_spent, spent as u64);
    assert_eq!(
        stats.est_input_tokens_saved,
        (totals.input_bytes_saved - totals.input_bytes_spent) / 4
    );

    let raw = stdout_str(&repo.run(&["stats", "--json"], None));
    assert!(raw.contains("\"input_bytes_spent\"") && raw.contains("\"rejected_edits\""));

    let text = stdout_str(&repo.run(&["stats"], None));
    assert!(text.contains(" in net, "), "{text}");
    assert!(text.contains("1 edits, 2 rejected, 0 commits"), "{text}");
    assert!(text.contains("ops: 2p/1f/1e/2r"), "{text}");
}

#[test]
fn sub_renames_across_three_files_in_one_transaction_and_commits() {
    let repo = TestRepo::new("sub-rename");
    repo.write("src/a.rs", "fn old_name() {}\nlet x = old_name();\n");
    repo.write("src/b.rs", "use a::old_name;\n");
    repo.write("src/c.rs", "// old_name old_name\nkeep\n");

    let sub_out = repo.run(
        &[
            "sub", "old_name", "new_name", "src/a.rs", "src/b.rs", "src/c.rs", "--expect", "5",
            "--intent", "rename",
        ],
        None,
    );
    assert_eq!(sub_out.status.code(), Some(0));
    assert_eq!(
        stdout_str(&sub_out),
        "OK tx#1 src/a.rs@v2 sub 2 matches on 2 lines (first 1, last 2)\n\
         OK tx#1 src/b.rs@v2 sub 1 matches on 1 lines (first 1, last 1)\n\
         OK tx#1 src/c.rs@v2 sub 2 matches on 1 lines (first 1, last 1)\n"
    );
    assert_eq!(repo.read("src/b.rs"), "use a::old_name;\n");

    let diff_out = stdout_str(&repo.run(&["diff", "--tx", "1"], None));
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
fn sub_span_capture_groups_diff_flag_and_undo() {
    let repo = TestRepo::new("sub-span");
    let original = "get_a()\r\nget_b(get_c())\r\nget_d()\r\nlast";
    repo.write("api.txt", original);

    let first = repo.run(
        &["replace", "api.txt@v1", "1", "--start", "get_a"],
        Some("top\nget_a()\n"),
    );
    assert_eq!(first.status.code(), Some(0));

    let sub_out = repo.run(
        &[
            "sub",
            r"get_(\w+)",
            "fetch_$1",
            "api.txt@v1",
            "--span",
            "2..3",
            "--diff",
        ],
        None,
    );
    assert_eq!(sub_out.status.code(), Some(0));
    assert_eq!(
        stdout_str(&sub_out),
        "OK tx#2 api.txt@v3 sub 3 matches on 2 lines (first 3, last 4)\n\
         --- a/api.txt\n+++ b/api.txt\n@@ -1,5 +1,5 @@\n top\n get_a()\n\
         -get_b(get_c())\n-get_d()\n+fetch_b(fetch_c())\n+fetch_d()\n last\n"
    );

    let hyphen = repo.run(&["sub", "^last$", "-end", "api.txt"], None);
    assert_eq!(hyphen.status.code(), Some(0));
    assert_eq!(
        stdout_str(&hyphen),
        "OK tx#3 api.txt@v4 sub 1 matches on 1 lines (first 5, last 5)\n"
    );

    for _ in 0..3 {
        assert_eq!(repo.run(&["undo"], None).status.code(), Some(0));
    }
    let retry = repo.run(&["sub", "get_", "fetch_", "api.txt", "--expect", "4"], None);
    assert_eq!(retry.status.code(), Some(0));
    assert!(!stdout_str(&retry).contains("fetch_"));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("api.txt"), original.replace("get_", "fetch_"));
}

#[test]
fn sub_rejections_stage_nothing_and_use_documented_exit_codes() {
    let repo = TestRepo::new("sub-reject");
    repo.write("a.txt", "foo one\nfoo two\nbar\n");
    repo.write("b.txt", "nothing here\n");

    let zero = repo.run(&["sub", "foo", "baz", "a.txt", "b.txt"], None);
    assert_eq!(zero.status.code(), Some(2));
    assert_eq!(
        stdout_str(&zero),
        "NO MATCH b.txt@v1: sub pattern 'foo' matches 0 lines\n"
    );

    let wrong = repo.run(&["sub", "foo", "baz", "a.txt", "--expect", "3"], None);
    assert_eq!(wrong.status.code(), Some(2));
    assert_eq!(
        stdout_str(&wrong),
        "MISMATCH sub expected 3 substitutions in total, found 2 (a.txt 2)\n"
    );

    let same = repo.run(&["sub", "foo", "foo", "a.txt"], None);
    assert_eq!(same.status.code(), Some(2));
    assert!(stdout_str(&same).starts_with("NO CHANGE a.txt@v1:"));

    let bad_regex = repo.run(&["sub", "(", "baz", "a.txt"], None);
    assert_eq!(bad_regex.status.code(), Some(3));
    assert!(stdout_str(&bad_regex).starts_with("invalid regex '(':"));

    let two_spans = repo.run(
        &["sub", "foo", "baz", "a.txt", "b.txt", "--span", "1"],
        None,
    );
    assert_eq!(two_spans.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&two_spans.stderr).contains("--span needs exactly one target"));

    let newline = repo.run(&["sub", "foo", "baz\nqux", "a.txt"], None);
    assert_eq!(newline.status.code(), Some(3));
    assert!(stdout_str(&newline).starts_with("sub replacement must not contain a newline"));

    let status = stdout_str(&repo.run(&["status", "--json"], None));
    assert!(!status.contains("a.txt"), "{status}");
    assert_eq!(
        stdout_str(&repo.run(&["log"], None)).matches("tx#").count(),
        0
    );

    let edit = repo.run(
        &["replace", "a.txt@v1", "2", "--start", "foo two"],
        Some("FOO\n"),
    );
    assert_eq!(edit.status.code(), Some(0));
    let conflict = repo.run(&["sub", "foo", "baz", "a.txt@v1", "--span", "1..2"], None);
    assert_eq!(conflict.status.code(), Some(2));
    assert!(stdout_str(&conflict).starts_with("CONFLICT a.txt@v2"));
    assert_eq!(repo.read("a.txt"), "foo one\nfoo two\nbar\n");
}

#[test]
fn sub_works_inside_json_batch_with_replace() {
    let repo = TestRepo::new("sub-batch");
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("b.txt", "x = two\ny = two\n");

    let payload = r#"{"ops":[
        {"op":"replace","path":"a.txt","version":1,"start":1,"end":1,"start_match":"one","text":"ONE\n"},
        {"op":"sub","path":"b.txt","version":1,"pattern":"(\\w) = two","replacement":"$1 = 2","expect":2}
    ],"expect_subs":2}"#;
    let out = repo.run(&["batch", "--intent", "mixed"], Some(payload));
    assert_eq!(out.status.code(), Some(0), "{}", stdout_str(&out));
    assert_eq!(
        stdout_str(&out),
        "OK tx#1 a.txt@v2 1..1 (+1 -1, rebased +0)\n1|ONE\n2|two\n\
         OK tx#1 b.txt@v2 sub 2 matches on 2 lines (first 1, last 2)\n"
    );

    let wrong = payload.replace("\"expect\":2", "\"expect\":1");
    let rejected = repo.run(&["batch"], Some(&wrong));
    assert_eq!(rejected.status.code(), Some(2));

    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "ONE\ntwo\nthree\n");
    assert_eq!(repo.read("b.txt"), "x = 2\ny = 2\n");
}

#[test]
fn sqlite_persistence_survives_daemon_stop_and_restart() {
    let repo = TestRepo::new("sqlite-restart");
    repo.write("a.txt", "one\ntwo\nthree\n");

    let peek = repo.run(&["--agent", "bot-a", "peek", "a.txt", "1..3"], None);
    assert_eq!(peek.status.code(), Some(0));

    let edit = repo.run(
        &[
            "--agent", "bot-a", "replace", "a.txt@v1", "2", "--start", "two", "--intent", "cap two",
        ],
        Some("TWO\n"),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));
    assert_eq!(repo.read("a.txt"), "one\ntwo\nthree\n");

    let stop = repo.run(&["shutdown"], None);
    assert_eq!(stop.status.code(), Some(0));

    let status = stdout_str(&repo.run(&["status"], None));
    assert!(status.contains("a.txt"), "{status}");
    assert!(status.contains("v2"), "{status}");

    let log = stdout_str(&repo.run(&["log"], None));
    assert!(log.contains("#1"), "{log}");
    assert!(log.contains("bot-a"), "{log}");
    assert!(log.contains("cap two"), "{log}");

    let stats_raw = stdout_str(&repo.run(&["stats", "--json"], None));
    let metrics: serde_json::Value = serde_json::from_str(&stats_raw).expect("valid stats json");
    assert_eq!(metrics["totals"]["peeks"].as_u64(), Some(1));
    assert_eq!(metrics["totals"]["edits"].as_u64(), Some(1));

    let undo = repo.run(&["--agent", "bot-a", "undo", "1"], None);
    assert_eq!(undo.status.code(), Some(0), "{}", stdout_str(&undo));

    let edit_again = repo.run(
        &["replace", "a.txt@v3", "2", "--start", "two"],
        Some("SECOND\n"),
    );
    assert_eq!(
        edit_again.status.code(),
        Some(0),
        "{}",
        stdout_str(&edit_again)
    );
    assert_eq!(repo.run(&["shutdown"], None).status.code(), Some(0));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\nSECOND\nthree\n");
}
