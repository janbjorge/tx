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
    assert!(stdout_str(&find_out).contains("src/lib.rs@v1:5"));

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
