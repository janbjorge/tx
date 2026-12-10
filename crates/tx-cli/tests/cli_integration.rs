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

fn replace_line_program(file: &str, line: usize, anchor: &str, new_lines: &[&str]) -> String {
    let mut program = format!("replace {{\n  file {file}\n  lines {line}..{line}\n");
    let _ = writeln!(program, "  first|{anchor}\n  last|{anchor}");
    for text in new_lines {
        let _ = writeln!(program, "  with|{text}");
    }
    program.push_str("}\n");
    program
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
        &["--agent", "alice", "exec", "--intent", "return 20"],
        Some("replace {\n  file src/lib.rs\n  block brace\n  where|fn beta\n  with|fn beta() {\n  with|    20\n  with|}\n}\n"),
    );
    assert_eq!(rep_out.status.code(), Some(0));
    assert!(stdout_str(&rep_out).contains("OK tx#1"));
    assert!(repo.read("src/lib.rs").contains("    2\n"));

    let agents_out = repo.run(&["agents"], None);
    assert_eq!(agents_out.status.code(), Some(0));
    assert!(stdout_str(&agents_out).contains("alice"));

    let undo_out = repo.run(&["--agent", "alice", "undo"], None);
    assert_eq!(undo_out.status.code(), Some(0));
    assert!(stdout_str(&undo_out).contains("REVERTED tx#1"));

    let second_replace = repo.run(
        &["--agent", "alice", "exec"],
        Some("replace {\n  file src/lib.rs\n  line\n  where|    2\n  with|    42\n}\n"),
    );
    assert_eq!(second_replace.status.code(), Some(0));

    let commit_out = repo.run(&["--agent", "alice", "commit"], None);
    assert_eq!(commit_out.status.code(), Some(0));
    assert!(repo.read("src/lib.rs").contains("    42\n"));
}

#[test]
fn concurrent_stale_rebase_and_conflict_exit_code_2() {
    let repo = TestRepo::new("rebase");
    repo.write("notes.txt", "line1\nline2\nline3\nline4\nline5\n");

    let first = repo.run(
        &["--agent", "bot-a", "batch"],
        Some(
            r#"{"ops":[{"op":"replace","path":"notes.txt","version":1,"start":1,"end":1,"start_match":"line1","text":"LINE1\nEXTRA\n"}]}"#,
        ),
    );
    assert_eq!(first.status.code(), Some(0));

    let second = repo.run(
        &["--agent", "bot-b", "batch"],
        Some(
            r#"{"ops":[{"op":"replace","path":"notes.txt","version":1,"start":5,"end":5,"start_match":"line5","text":"LINE5\n"}]}"#,
        ),
    );
    assert_eq!(second.status.code(), Some(0));
    assert!(stdout_str(&second).contains("rebased +1"));

    let conflict = repo.run(
        &["--agent", "bot-c", "batch"],
        Some(
            r#"{"ops":[{"op":"replace","path":"notes.txt","version":1,"start":1,"end":1,"start_match":"line1","text":"CLASH\n"}]}"#,
        ),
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
        &["exec"],
        Some(&replace_line_program(
            "config.toml@v1",
            1,
            "port",
            &["port = 9090"],
        )),
    );
    assert_eq!(staged.status.code(), Some(0));

    repo.write("config.toml", "port = 7070\n");

    let stale = repo.run(
        &["exec"],
        Some(&replace_line_program(
            "config.toml@v2",
            1,
            "port",
            &["port = 9999"],
        )),
    );
    assert_eq!(stale.status.code(), Some(4));
    let text = stdout_str(&stale);
    assert!(text.starts_with("error: STALE config.toml ("), "{text}");
    assert!(text.contains(" --> program:2\n"), "{text}");
    assert!(text.contains("^^^"), "{text}");
}

#[test]
fn insert_delete_move_and_env_vars() {
    let repo = TestRepo::new("ops");
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("b.txt", "header\n");

    let ins = repo.run_with_env(
        &["exec"],
        Some("insert {\n  file a.txt\n  after line\n  where|one\n  with|inserted\n}\n"),
        &[("TX_AGENT", "env-bot")],
    );
    assert_eq!(ins.status.code(), Some(0));

    let log_out = repo.run(&["log", "--by", "env-bot"], None);
    assert_eq!(log_out.status.code(), Some(0));
    assert!(stdout_str(&log_out).contains("env-bot"));

    // The move names a line that env-bot added, so the mover reads it first.
    let read = repo.run(&["peek", "a.txt"], None);
    assert_eq!(read.status.code(), Some(0));

    let mov = repo.run(
        &["exec"],
        Some(
            "move {\n  file a.txt\n  line\n  where|inserted\n  to file b.txt\n  to after line\n  to where|header\n}\n",
        ),
    );
    assert_eq!(mov.status.code(), Some(0));

    let del = repo.run(
        &["exec"],
        Some("delete {\n  file a.txt\n  line\n  where|three\n}\n"),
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
        &["batch"],
        Some(
            r#"{"ops":[{"op":"replace","path":"a.txt","version":1,"start":2,"end":3,"start_match":"two","text":"A\nB\nC\nD\n"}]}"#,
        ),
    );
    assert_eq!(replaced.status.code(), Some(0));
    assert_eq!(
        stdout_str(&replaced),
        "OK tx#1 a.txt@v2 2..5 (+4 -2, rebased +0)\n1|one\n2|A\n  ... (2 lines)\n5|D\n6|four\n"
    );

    let deleted = repo.run(
        &["batch"],
        Some(
            r#"{"ops":[{"op":"delete","path":"a.txt","version":2,"start":2,"end":5,"start_match":"A"}]}"#,
        ),
    );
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
        &["batch"],
        Some(
            r#"{"ops":[{"op":"replace","path":"a.txt","version":1,"start":3,"end":4,"start_match":"two","text":"NEW\n"}]}"#,
        ),
    );
    assert_eq!(snapped.status.code(), Some(0));
    assert_eq!(
        stdout_str(&snapped),
        "OK tx#1 a.txt@v2 2..2 (+1 -3, rebased +0) snapped start 3->2\n1|one\n2|NEW\n3|five\n"
    );

    let inserted = repo.run(
        &["--agent", "bot", "batch"],
        Some(
            r#"{"ops":[{"op":"insert","path":"a.txt","version":2,"pos":"after:3","match":"six","raw":true,"text":"X\n"}]}"#,
        ),
    );
    assert_eq!(inserted.status.code(), Some(0));
    assert_eq!(
        stdout_str(&inserted),
        "OK tx#2 a.txt@v3 5..5 (inserted, +1 -0, rebased +0) snapped anchor 3->4\n\
         4|six\n5|X\n6|seven\n"
    );

    let far = repo.run(
        &["batch"],
        Some(
            r#"{"ops":[{"op":"replace","path":"a.txt","version":3,"start":5,"end":5,"start_match":"one","text":"FAR\n"}]}"#,
        ),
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
        &["batch"],
        Some(
            r#"{"ops":[{"op":"delete","path":"big.txt","version":1,"start":51,"end":250,"start_match":"absent"}]}"#,
        ),
    );
    assert_eq!(conflict.status.code(), Some(2));
    let text = stdout_str(&conflict);
    assert!(text.starts_with(
        "CONFLICT big.txt@v1: checksum mismatch at line 51: expected \"absent\"\n\
         big.txt@v1  47..55 (9/300 lines)\n47|row-047;\n"
    ));
    assert!(!text.contains("found"));

    let newer = repo.run(
        &["batch"],
        Some(r#"{"ops":[{"op":"delete","path":"big.txt","version":9,"start":51,"end":250}]}"#),
    );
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
        &["batch", "--diff"],
        Some(
            r#"{"ops":[{"op":"replace","path":"a.txt","version":1,"start":2,"end":2,"start_match":"two","text":"TWO\n"}]}"#,
        ),
    );
    assert_eq!(replaced.status.code(), Some(0));
    assert_eq!(
        stdout_str(&replaced),
        "OK tx#1 a.txt@v2 2..2 (+1 -1, rebased +0)\n\
         --- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
    );

    let inserted = repo.run(
        &["batch", "--diff"],
        Some(
            r#"{"ops":[{"op":"insert","path":"a.txt","version":2,"pos":"after:1","raw":true,"text":"new\n"}]}"#,
        ),
    );
    assert_eq!(inserted.status.code(), Some(0));
    let inserted_text = stdout_str(&inserted);
    assert!(inserted_text.starts_with("OK tx#2 a.txt@v3 2..2 (inserted, +1 -0, rebased +0)\n"));
    assert!(inserted_text.contains("--- a/a.txt\n+++ b/a.txt\n"));
    assert!(inserted_text.contains("+new\n"));
    assert!(!inserted_text.contains("2|new"));

    let moved = repo.run(
        &["batch", "--diff"],
        Some(
            r#"{"ops":[{"op":"move","path":"a.txt","version":3,"start":2,"end":2,"to_path":"b.txt","to_version":1,"to_pos":"after:1"}]}"#,
        ),
    );
    assert_eq!(moved.status.code(), Some(0));
    let moved_text = stdout_str(&moved);
    assert!(moved_text.contains("-new\n"));
    assert!(moved_text.contains("--- a/b.txt\n+++ b/b.txt\n"));
    assert!(moved_text.contains("+new\n"));

    let deleted = repo.run(
        &["batch", "--diff"],
        Some(r#"{"ops":[{"op":"delete","path":"a.txt","version":4,"start":3,"end":3}]}"#),
    );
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
        &["--agent", "alice", "exec"],
        Some(&replace_line_program(
            "src/big.rs@v1",
            2,
            "line_002",
            &["line_002: updated"],
        )),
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
        &["exec"],
        Some(&replace_line_program(
            "src/big.rs@v1",
            2,
            "line_002",
            &["line_002: updated"],
        )),
    );
    assert_eq!(edit_out.status.code(), Some(0));
    let rejected = repo.run(
        &["exec"],
        Some(&replace_line_program(
            "src/big.rs@v2",
            90,
            "absent anchor",
            &["never applied"],
        )),
    );
    assert_eq!(rejected.status.code(), Some(2));
    let no_match = repo.run(
        &["exec"],
        Some("sub {\n  file src/big.rs\n  all lines\n  find|absent_symbol\n  with|other\n  expect 1\n}\n"),
    );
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
        &["exec", "--intent", "rename"],
        Some(
            "sub {\n  file src/a.rs src/b.rs src/c.rs\n  all lines\n  find|old_name\n  with|new_name\n  expect 5\n}\n",
        ),
    );
    assert_eq!(sub_out.status.code(), Some(0));
    assert_eq!(
        stdout_str(&sub_out),
        "OK tx#1 line 1: sub 5 substitutions in src/a.rs@v2 src/b.rs@v2 src/c.rs@v2\n"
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
        &["exec"],
        Some(&replace_line_program(
            "api.txt@v1",
            1,
            "get_a",
            &["top", "get_a()"],
        )),
    );
    assert_eq!(first.status.code(), Some(0));

    let sub_out = repo.run(
        &["exec", "--diff"],
        Some(
            "sub {\n  file api.txt@v1\n  lines 2..3\n  first|get_b\n  last|get_d\n  find|get_(\\w+)\n  with|fetch_$1\n  expect 3\n}\n",
        ),
    );
    assert_eq!(sub_out.status.code(), Some(0));
    let sub_text = stdout_str(&sub_out);
    assert!(
        sub_text.starts_with("OK tx#2 line 1: sub 3 substitutions in api.txt@v3\n"),
        "{sub_text}"
    );
    assert!(
        sub_text.contains("-get_b(get_c())\r\n-get_d()\r\n+fetch_b(fetch_c())\r\n+fetch_d()\r\n"),
        "{sub_text}"
    );

    let hyphen = repo.run(
        &["exec"],
        Some("sub {\n  file api.txt\n  all lines\n  find|^last$\n  with|-end\n  expect 1\n}\n"),
    );
    assert_eq!(hyphen.status.code(), Some(0));
    assert_eq!(
        stdout_str(&hyphen),
        "OK tx#3 line 1: sub 1 substitution in api.txt@v4\n"
    );

    for _ in 0..3 {
        assert_eq!(repo.run(&["undo"], None).status.code(), Some(0));
    }
    let retry = repo.run(
        &["exec"],
        Some("sub {\n  file api.txt\n  all lines\n  find|get_\n  with|fetch_\n  expect 4\n}\n"),
    );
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

    let zero = repo.run(
        &["batch"],
        Some(
            r#"{"ops":[{"op":"sub","path":"a.txt","version":1,"pattern":"foo","replacement":"baz"},{"op":"sub","path":"b.txt","version":1,"pattern":"foo","replacement":"baz"}]}"#,
        ),
    );
    assert_eq!(zero.status.code(), Some(2));
    assert_eq!(
        stdout_str(&zero),
        "NO MATCH b.txt@v1: sub pattern 'foo' matches 0 lines\n"
    );

    let wrong = repo.run(
        &["batch"],
        Some(
            r#"{"ops":[{"op":"sub","path":"a.txt","version":1,"pattern":"foo","replacement":"baz"}],"expect_subs":3}"#,
        ),
    );
    assert_eq!(wrong.status.code(), Some(2));
    assert_eq!(
        stdout_str(&wrong),
        "MISMATCH sub expected 3 substitutions in total, found 2 (a.txt 2)\n"
    );

    let same = repo.run(
        &["batch"],
        Some(r#"{"ops":[{"op":"sub","path":"a.txt","version":1,"pattern":"foo","replacement":"foo"}]}"#),
    );
    assert_eq!(same.status.code(), Some(2));
    assert!(stdout_str(&same).starts_with("NO CHANGE a.txt@v1:"));

    let bad_regex = repo.run(
        &["batch"],
        Some(r#"{"ops":[{"op":"sub","path":"a.txt","version":1,"pattern":"(","replacement":"baz"}]}"#),
    );
    assert_eq!(bad_regex.status.code(), Some(3));
    assert!(stdout_str(&bad_regex).starts_with("invalid regex '(':"));

    let newline = repo.run(
        &["batch"],
        Some(
            r#"{"ops":[{"op":"sub","path":"a.txt","version":1,"pattern":"foo","replacement":"baz\nqux"}]}"#,
        ),
    );
    assert_eq!(newline.status.code(), Some(3));
    assert!(stdout_str(&newline).starts_with("sub replacement must not contain a newline"));

    let status = stdout_str(&repo.run(&["status", "--json"], None));
    assert!(!status.contains("a.txt"), "{status}");
    assert_eq!(
        stdout_str(&repo.run(&["log"], None)).matches("tx#").count(),
        0
    );

    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("a.txt@v1", 2, "foo two", &["FOO"])),
    );
    assert_eq!(edit.status.code(), Some(0));
    let conflict = repo.run(
        &["batch"],
        Some(
            r#"{"ops":[{"op":"sub","path":"a.txt","version":1,"pattern":"foo","replacement":"baz","start":1,"end":2}]}"#,
        ),
    );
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
        &["--agent", "bot-a", "exec", "--intent", "cap two"],
        Some(&replace_line_program("a.txt@v1", 2, "two", &["TWO"])),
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
        &["exec"],
        Some(&replace_line_program("a.txt@v3", 2, "two", &["SECOND"])),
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

fn commit_then_start_session(repo: &TestRepo, versioned_path: &str) {
    let before = repo.run(
        &["exec"],
        Some(&replace_line_program(versioned_path, 1, "a", &["A"])),
    );
    assert_eq!(before.status.code(), Some(0), "{}", stdout_str(&before));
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

    // No daemon running yet -> Allow (exit 0, empty stdout).
    for payload in [&claude_payload, &cursor_payload] {
        let out = repo.run(&["hook"], Some(payload));
        assert_eq!(out.status.code(), Some(0));
        assert!(stdout_str(&out).is_empty(), "{}", stdout_str(&out));
    }

    // A commit before the session starts stays out of the session summary.
    commit_then_start_session(&repo, "old.txt@v1");

    // Daemon running after read-only peek with no edits -> Allow.
    assert_eq!(
        repo.run(&["peek", "notes.txt", "1..3"], None).status.code(),
        Some(0)
    );
    for payload in [&claude_payload, &cursor_payload] {
        let out = repo.run(&["hook"], Some(payload));
        assert_eq!(out.status.code(), Some(0));
        assert!(stdout_str(&out).is_empty(), "{}", stdout_str(&out));
    }

    // Stage an edit in RAM -> both hooks block and name the dirty file.
    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("notes.txt@v1", 2, "two", &["TWO"])),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));

    let claude_dirty = repo.run(&["hook"], Some(&claude_payload));
    assert_eq!(claude_dirty.status.code(), Some(0));
    let claude_dirty_json: serde_json::Value =
        serde_json::from_str(&stdout_str(&claude_dirty)).expect("valid claude block json");
    assert_eq!(claude_dirty_json["decision"].as_str(), Some("block"));
    let claude_reason = claude_dirty_json["reason"].as_str().unwrap_or("");
    assert!(claude_reason.contains("notes.txt"), "{claude_reason}");

    let cursor_dirty = repo.run(&["hook"], Some(&cursor_payload));
    assert_eq!(cursor_dirty.status.code(), Some(0));
    let cursor_dirty_json: serde_json::Value =
        serde_json::from_str(&stdout_str(&cursor_dirty)).expect("valid cursor block json");
    let cursor_followup = cursor_dirty_json["followup_message"].as_str().unwrap_or("");
    assert!(cursor_followup.contains("notes.txt"), "{cursor_followup}");

    // Commit edits -> both hooks emit session summary with counts.
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));

    let claude_clean = repo.run(&["hook"], Some(&claude_payload));
    assert_eq!(claude_clean.status.code(), Some(0));
    let claude_clean_json: serde_json::Value =
        serde_json::from_str(&stdout_str(&claude_clean)).expect("valid claude summary json");
    assert!(claude_clean_json.get("decision").is_none());
    let sys_msg = claude_clean_json["systemMessage"].as_str().unwrap_or("");
    assert!(sys_msg.contains("1 files modified"), "{sys_msg}");
    assert!(sys_msg.contains("+1/-1"), "{sys_msg}");
    assert!(sys_msg.contains("notes.txt"), "{sys_msg}");
    assert!(!sys_msg.contains("old.txt"), "{sys_msg}");

    let cursor_clean = repo.run(&["hook"], Some(&cursor_payload));
    assert_eq!(cursor_clean.status.code(), Some(0));
    let cursor_clean_json: serde_json::Value =
        serde_json::from_str(&stdout_str(&cursor_clean)).expect("valid cursor summary json");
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
        Some(&replace_line_program("a.txt@v1", 2, "two", &["TWO"])),
        &[("TX_AGENT", "bob")],
    );
    assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));

    // Another actor's staged file does not block alice.
    let alice = repo.run_with_env(&["hook"], Some(&payload), &[("TX_AGENT", "alice")]);
    assert_eq!(alice.status.code(), Some(0));
    assert!(stdout_str(&alice).is_empty(), "{}", stdout_str(&alice));

    // Only bob blocks. A caller without an actor is the default actor
    // `agent`, which staged nothing here.
    let bob = repo.run_with_env(&["hook"], Some(&payload), &[("TX_AGENT", "bob")]);
    assert!(stdout_str(&bob).contains("a.txt"), "{}", stdout_str(&bob));
    let anonymous = repo.run(&["hook"], Some(&payload));
    assert!(
        stdout_str(&anonymous).is_empty(),
        "{}",
        stdout_str(&anonymous)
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
fn hook_from_subdirectory_finds_workspace_with_running_daemon() {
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
    assert_eq!(blocked.status.code(), Some(2), "{}", stdout_str(&blocked));

    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("top.txt@v1", 2, "two", &["TWO"])),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));
    let stop = run_hook_without_root(&sub, &stop_hook_payload("Stop", &sub), &[]);
    assert!(
        stdout_str(&stop).contains("top.txt"),
        "{}",
        stdout_str(&stop)
    );
}

#[test]
fn top_help_says_usage_errors_exit_two() {
    let repo = TestRepo::new("help-exit-codes");
    let help = repo.run(&["--help"], None);
    let text = stdout_str(&help);
    assert!(
        text.contains("2 conflict/mismatch or usage error"),
        "{text}"
    );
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
        let program = replace_line_program(&format!("{name}@v1"), 2, "two", &["TWO"]);
        let edit = repo.run_with_env(&["exec"], Some(&program), &[("TX_AGENT", actor)]);
        assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));
    }
    let payload = stop_hook_payload("Stop", &repo.dir);

    let bob = repo.run_with_env(&["hook"], Some(&payload), &[("TX_AGENT", "bob")]);
    let bob_json: serde_json::Value = serde_json::from_str(&stdout_str(&bob)).expect("block json");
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

    let program = replace_line_program("a.txt@v1", 2, "two", &["TWO"]);
    let edit = repo.run_with_env(&["exec"], Some(&program), &[("TX_AGENT", "bob")]);
    assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));
    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));

    let stop = session("Stop");
    let alice = repo.run_with_env(&["hook"], Some(&stop), &[("TX_AGENT", "alice")]);
    assert!(stdout_str(&alice).is_empty(), "{}", stdout_str(&alice));
    let bob = repo.run_with_env(&["hook"], Some(&stop), &[("TX_AGENT", "bob")]);
    assert!(stdout_str(&bob).contains("a.txt"), "{}", stdout_str(&bob));
}

#[test]
fn reload_after_external_delete_of_dirty_file_unblocks_commit_and_survives_restart() {
    let repo = TestRepo::new("reload-deleted");
    repo.write("notes.txt", "alpha\nbeta\n");

    let edit = repo.run(
        &["exec"],
        Some(&replace_line_program("notes.txt@v1", 2, "beta", &["BETA"])),
    );
    assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));

    fs::remove_file(repo.dir.join("notes.txt")).expect("delete staged file on disk");

    let stale = repo.run(&["commit"], None);
    assert_eq!(stale.status.code(), Some(4), "{}", stdout_str(&stale));
    assert!(
        stdout_str(&stale).contains("STALE"),
        "{}",
        stdout_str(&stale)
    );

    let missing = repo.run(&["reload", "never_buffered.txt"], None);
    assert_eq!(missing.status.code(), Some(3), "{}", stdout_str(&missing));

    let reloaded = repo.run(&["reload", "notes.txt"], None);
    assert_eq!(reloaded.status.code(), Some(0), "{}", stdout_str(&reloaded));

    let status_json: serde_json::Value =
        serde_json::from_str(&stdout_str(&repo.run(&["status", "--json"], None)))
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
        stdout_str(&commit_ok)
    );

    // Verify clean state survives daemon shutdown and restart.
    assert_eq!(repo.run(&["shutdown"], None).status.code(), Some(0));
    let restarted_status: serde_json::Value =
        serde_json::from_str(&stdout_str(&repo.run(&["status", "--json"], None)))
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
        stdout_str(&commit_after_restart)
    );
}

fn stage_export_transactions(repo: &TestRepo) {
    let programs = [
        (
            "replace line",
            replace_line_program("alpha.txt@v1", 2, "two", &["TWO"]),
        ),
        (
            "insert line",
            "insert {\n  file alpha.txt\n  after last line\n  with|five\n}\n".to_string(),
        ),
        (
            "delete line",
            "delete {\n  file alpha.txt\n  line\n  where|one\n}\n".to_string(),
        ),
        (
            "substitute foo",
            "sub {\n  file beta.txt\n  all lines\n  find|foo\n  with|baz\n  expect 2\n}\n"
                .to_string(),
        ),
        (
            "populate empty",
            "insert {\n  file empty.txt\n  before first line\n  with|hello\n}\n".to_string(),
        ),
    ];
    for (intent, program) in &programs {
        let out = repo.run(&["exec", "--intent", intent], Some(program));
        assert_eq!(out.status.code(), Some(0), "{}", stdout_str(&out));
    }
}

fn extract_sorted_patches(repo_dir: &std::path::Path, archive_name: &str) -> Vec<PathBuf> {
    let extract_dir = repo_dir.join("extracted");
    fs::create_dir_all(&extract_dir).expect("create extract dir");
    let untar = Command::new("tar")
        .args(["-xzf", archive_name, "-C", "extracted"])
        .current_dir(repo_dir)
        .output()
        .expect("extract patch archive");
    assert!(
        untar.status.success(),
        "tar failed: {}",
        String::from_utf8_lossy(&untar.stderr)
    );

    let mut patch_paths = Vec::new();
    for entry in fs::read_dir(&extract_dir).expect("read extract dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("patch") {
            patch_paths.push(path);
        }
    }
    patch_paths.sort();
    patch_paths
}

#[test]
fn export_tar_patches_pass_git_apply_check_and_apply_cleanly_in_sequence() {
    let repo = TestRepo::new("export-git-apply");
    repo.write("alpha.txt", "one\ntwo\nthree\nfour\n");
    repo.write("beta.txt", "foo = 1\nfoo = 2\nbar = 3\n");
    repo.write("empty.txt", "");
    init_git_repo(&repo);
    stage_export_transactions(&repo);

    let no_actor = repo.run(&["export", "--tar", "none.tar.gz", "--by", "nobody"], None);
    assert_eq!(no_actor.status.code(), Some(3), "{}", stdout_str(&no_actor));

    let tar_out = repo.run(&["export", "--tar", "patches.tar.gz"], None);
    assert_eq!(tar_out.status.code(), Some(0), "{}", stdout_str(&tar_out));

    let patch_paths = extract_sorted_patches(&repo.dir, "patches.tar.gz");
    assert_eq!(patch_paths.len(), 5, "expected 5 patches: {patch_paths:?}");

    for patch_path in &patch_paths {
        let patch_str = patch_path.to_str().expect("utf8 patch path");
        let check = run_git(&repo.dir, &["apply", "--check", patch_str]);
        assert!(
            check.status.success(),
            "git apply --check failed for {patch_str}: {}",
            String::from_utf8_lossy(&check.stderr)
        );
        let apply = run_git(&repo.dir, &["apply", patch_str]);
        assert!(
            apply.status.success(),
            "git apply failed for {patch_str}: {}",
            String::from_utf8_lossy(&apply.stderr)
        );
    }

    assert_eq!(repo.read("alpha.txt"), "TWO\nthree\nfour\nfive\n");
    assert_eq!(repo.read("beta.txt"), "baz = 1\nbaz = 2\nbar = 3\n");
    assert_eq!(repo.read("empty.txt"), "hello\n");
}

#[cfg(unix)]
fn write_fake_editor(dir: &std::path::Path, name: &str, args_log: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script_path = dir.join(name);
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n",
        args_log.display()
    );
    fs::write(&script_path, script).expect("write fake editor");
    let mut perms = fs::metadata(&script_path)
        .expect("editor metadata")
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script_path, perms).expect("chmod fake editor");
    script_path
}

#[cfg(unix)]
#[test]
fn open_launches_neovim_diff_cleans_preview_and_keeps_disk_untouched() {
    let repo = TestRepo::new("open-nvim");
    repo.write("src/lib.rs", "fn old() {}\n");

    let rep = repo.run(
        &["exec", "--intent", "rename fn"],
        Some(&replace_line_program(
            "src/lib.rs@v1",
            1,
            "fn old",
            &["fn staged() {}"],
        )),
    );
    assert_eq!(rep.status.code(), Some(0));

    let bin_dir = std::env::temp_dir().join(format!("tx-fake-nvim-{}", std::process::id()));
    fs::create_dir_all(&bin_dir).expect("create fake bin dir");
    let args_log = bin_dir.join("nvim-args.txt");
    let fake_nvim = write_fake_editor(&bin_dir, "nvim", &args_log);

    let out = repo.run(
        &[
            "open",
            "src/lib.rs",
            "--editor",
            fake_nvim.to_str().expect("utf8 path"),
        ],
        None,
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(stdout_str(&out), "OK opened src/lib.rs@v2 (nvim)\n");

    let logged = fs::read_to_string(&args_log).expect("read args log");
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(lines.len(), 4, "expected -d, --, disk, preview: {lines:?}");
    assert_eq!(lines[0], "-d");
    assert_eq!(lines[1], "--");
    assert!(lines[2].ends_with("src/lib.rs"));
    let preview = PathBuf::from(lines[3]);
    assert!(preview.starts_with(std::env::temp_dir()));
    assert_eq!(preview.extension().and_then(|ext| ext.to_str()), Some("rs"));
    assert!(
        !preview.exists(),
        "blocking editor preview should be cleaned up"
    );
    assert_eq!(repo.read("src/lib.rs"), "fn old() {}\n");

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(unix)]
#[test]
fn open_launches_zed_with_line_no_diff_and_rejects_bad_inputs() {
    let repo = TestRepo::new("open-zed");
    repo.write("src/app.ts", "const a = 1;\nconst b = 2;\n");

    let program = replace_line_program("src/app.ts@v1", 2, "const b", &["const b = 42;"]);
    let rep = repo.run(&["exec"], Some(&program));
    assert_eq!(rep.status.code(), Some(0));

    let bin_dir = std::env::temp_dir().join(format!("tx-fake-zed-{}", std::process::id()));
    fs::create_dir_all(&bin_dir).expect("create fake bin dir");
    let args_log = bin_dir.join("zed-args.txt");
    let fake_zed = write_fake_editor(&bin_dir, "zed", &args_log);

    let out = repo.run(
        &[
            "open",
            "src/app.ts",
            "--editor",
            fake_zed.to_str().expect("utf8 path"),
            "--no-diff",
            "--line",
            "2",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout_str(&out), "OK opened src/app.ts@v2 (zed)\n");

    let logged = fs::read_to_string(&args_log).expect("read args log");
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(lines.len(), 2, "expected --, preview:line: {lines:?}");
    assert_eq!(lines[0], "--");
    let preview_str = lines[1].strip_suffix(":2").expect("zed :line suffix");
    let preview = PathBuf::from(preview_str);
    assert!(preview.starts_with(std::env::temp_dir()));
    assert!(preview.exists(), "non-blocking zed preview remains on disk");
    assert_eq!(
        fs::read_to_string(&preview).expect("read preview"),
        "const a = 1;\nconst b = 42;\n"
    );
    let _ = fs::remove_file(&preview);

    let missing = repo.run(
        &[
            "open",
            "missing.rs",
            "--editor",
            fake_zed.to_str().expect("utf8"),
        ],
        None,
    );
    assert_eq!(missing.status.code(), Some(3));
    assert!(stdout_str(&missing).contains("not staged in workspace"));

    let empty_editor = repo.run(&["open", "src/app.ts", "--editor", ""], None);
    assert_eq!(empty_editor.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&empty_editor.stderr).contains("editor command cannot be empty")
    );

    let zero_line = repo.run(
        &[
            "open",
            "src/app.ts",
            "--editor",
            fake_zed.to_str().expect("utf8"),
            "--line",
            "0",
        ],
        None,
    );
    assert_eq!(zero_line.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&zero_line.stderr).contains("--line must be >= 1"));

    let _ = fs::remove_dir_all(bin_dir);
}

#[test]
fn quickfix_empty_and_conflicting_flags() {
    let repo = TestRepo::new("quickfix-empty");
    repo.write("src/lib.rs", "fn main() {}\n");

    let empty_status = repo.run(&["status", "--qf"], None);
    assert_eq!(empty_status.status.code(), Some(0));
    assert_eq!(stdout_str(&empty_status), "");

    let empty_diff = repo.run(&["diff", "--qf"], None);
    assert_eq!(empty_diff.status.code(), Some(0));
    assert_eq!(stdout_str(&empty_diff), "");

    let status_conflict = repo.run(&["status", "--qf", "--json"], None);
    assert_ne!(status_conflict.status.code(), Some(0));

    let diff_conflict = repo.run(&["diff", "--qf", "--tx", "1"], None);
    assert_ne!(diff_conflict.status.code(), Some(0));
}

#[test]
fn quickfix_status_and_diff_emit_sorted_hunks_and_respect_filters() {
    let repo = TestRepo::new("quickfix-hunks");
    repo.write(
        "src/b.rs",
        "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n",
    );
    repo.write("src/a.rs", "alpha\nbeta\n");

    let edit_b1 = repo.run(
        &["--agent", "alice", "exec"],
        Some(&replace_line_program(
            "src/b.rs@v1",
            1,
            "line1",
            &["line1_edited"],
        )),
    );
    assert_eq!(edit_b1.status.code(), Some(0));

    let edit_b2 = repo.run(
        &["--agent", "alice", "exec"],
        Some(&replace_line_program(
            "src/b.rs@v2",
            10,
            "line10",
            &["line10_edited"],
        )),
    );
    assert_eq!(edit_b2.status.code(), Some(0));

    let edit_a = repo.run(
        &["--agent", "bob", "exec"],
        Some(&replace_line_program(
            "src/a.rs@v1",
            2,
            "beta",
            &["beta_edited"],
        )),
    );
    assert_eq!(edit_a.status.code(), Some(0));

    let status_out = repo.run(&["status", "--qf"], None);
    assert_eq!(status_out.status.code(), Some(0));
    let status_text = stdout_str(&status_out);
    assert!(!status_text.contains('\x1b'));
    let status_lines: Vec<&str> = status_text.lines().collect();
    assert_eq!(status_lines.len(), 2);
    assert!(status_lines[0].starts_with("src/a.rs:1:1: +1 -1 (1 tx, bob)"));
    assert!(status_lines[1].starts_with("src/b.rs:1:1: +2 -2 (2 tx, alice)"));

    let diff_out = repo.run(&["diff", "--qf"], None);
    assert_eq!(diff_out.status.code(), Some(0));
    let diff_text = stdout_str(&diff_out);
    assert!(!diff_text.contains('\x1b'));
    let diff_lines: Vec<&str> = diff_text.lines().collect();
    assert_eq!(diff_lines.len(), 3);
    assert!(diff_lines[0].starts_with("src/a.rs:1:1: [+1 -1] (bob) "));
    assert!(diff_lines[1].starts_with("src/b.rs:1:1: [+2 -2] (alice) "));
    assert!(diff_lines[2].starts_with("src/b.rs:7:1: [+2 -2] (alice) "));

    let by_bob = repo.run(&["diff", "--qf", "--by", "bob"], None);
    assert_eq!(by_bob.status.code(), Some(0));
    let by_bob_text = stdout_str(&by_bob);
    assert_eq!(by_bob_text.lines().count(), 1);
    assert!(by_bob_text.starts_with("src/a.rs:1:1:"));

    let only_b = repo.run(&["diff", "--qf", "src/b.rs"], None);
    assert_eq!(only_b.status.code(), Some(0));
    assert_eq!(stdout_str(&only_b).lines().count(), 2);
}

#[test]
fn quickfix_diff_resolves_paths_rejects_escape_and_isolates_actor_hunks() {
    let repo = TestRepo::new("quickfix-paths-actor");
    repo.write(
        "src/b.rs",
        "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n",
    );

    let edit_alice = repo.run(
        &["--agent", "alice", "exec"],
        Some(&replace_line_program(
            "src/b.rs@v1",
            1,
            "line1",
            &["line1_alice"],
        )),
    );
    assert_eq!(edit_alice.status.code(), Some(0));

    let edit_bob = repo.run(
        &["--agent", "bob", "exec"],
        Some(&replace_line_program(
            "src/b.rs@v2",
            10,
            "line10",
            &["line10_bob"],
        )),
    );
    assert_eq!(edit_bob.status.code(), Some(0));

    let dot_rel = repo.run(&["diff", "--qf", "./src/b.rs"], None);
    assert_eq!(dot_rel.status.code(), Some(0));
    assert_eq!(stdout_str(&dot_rel).lines().count(), 2);

    let abs_path = repo.dir.join("src/b.rs");
    let abs_str = abs_path.to_str().expect("utf8 path");
    let abs_out = repo.run(&["diff", "--qf", abs_str], None);
    assert_eq!(abs_out.status.code(), Some(0));
    assert_eq!(stdout_str(&abs_out).lines().count(), 2);

    let escape_out = repo.run(&["diff", "--qf", "../outside.txt"], None);
    assert_eq!(escape_out.status.code(), Some(3));

    let by_alice = repo.run(&["diff", "--qf", "--by", "alice"], None);
    assert_eq!(by_alice.status.code(), Some(0));
    let by_alice_text = stdout_str(&by_alice);
    let alice_lines: Vec<&str> = by_alice_text.lines().collect();
    assert_eq!(alice_lines.len(), 1);
    assert!(alice_lines[0].starts_with("src/b.rs:1:1: [+1 -1] (alice) "));
}

const MOVE_AND_IMPORT_PROGRAM: &str = "\
move {
  file pipeline.py
  block indent
  where|def parse_kv_pairs(
  to file parsers.py
  to after last line
}

sub {
  file pipeline.py
  all lines
  find|^(from parsers import .*)$
  with|$1, parse_kv_pairs
  expect 1
}
";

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
    assert_eq!(out.status.code(), Some(0), "{}", stdout_str(&out));

    let diff = stdout_str(&repo.run(&["diff"], None));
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

    let program = "replace {\n  file a.txt\n  line\n  where|two\n  with|TWO\n}\n";
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(0), "{}", stdout_str(&out));
    assert_eq!(repo.read("a.txt"), "one\ntwo\nthree\n");

    let diff = stdout_str(&repo.run(&["diff"], None));
    assert!(diff.contains("-two\n+TWO\n"), "{diff}");

    assert_eq!(repo.run(&["commit"], None).status.code(), Some(0));
    assert_eq!(repo.read("a.txt"), "one\nTWO\nthree\n");
}

#[test]
fn exec_broken_program_exits_3_with_line_message_and_stages_nothing() {
    let repo = TestRepo::new("exec-broken");
    repo.write("a.txt", "one\ntwo\n");

    let out = repo.run(&["exec"], Some("replace {\n  file a.txt\n  Line\n}\n"));
    assert_eq!(out.status.code(), Some(3));
    assert!(
        stdout_str(&out).starts_with("error: "),
        "{}",
        stdout_str(&out)
    );

    let missing = "delete {\n  file nope.txt\n  line\n  where|x\n}\n";
    let out = repo.run(&["exec"], Some(missing));
    assert_eq!(out.status.code(), Some(3));
    let expected = [
        "error: file nope.txt does not exist",
        " --> program:2",
        "  |",
        "2 |   file nope.txt",
        "  |        ^^^^^^^^",
        "note: a path is relative to the workspace root",
        "",
        "error: program rejected with 1 error; nothing staged",
        "",
    ]
    .join("\n");
    assert_eq!(stdout_str(&out), expected);

    let status = stdout_str(&repo.run(&["status"], None));
    assert!(status.contains("staged_tx: 0"), "{status}");
}

#[test]
fn exec_expect_mismatch_exits_2_and_stages_nothing() {
    let repo = TestRepo::new("exec-expect");
    repo.write("a.txt", "foo\nfoo\nbar\n");

    let program = "sub {\n  file a.txt\n  all lines\n  find|foo\n  with|baz\n  expect 3\n}\n";
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(2), "{}", stdout_str(&out));
    let text = stdout_str(&out);
    assert!(
        text.starts_with("error: the pattern has 2 matches, not 3\n --> program:6\n"),
        "{text}"
    );
    assert!(text.contains("^ found 2 in a.txt\n"), "{text}");
    assert!(
        text.contains("help: write this if all 2 are intended"),
        "{text}"
    );
    assert!(text.contains("\n  expect 2\n"), "{text}");

    let status = stdout_str(&repo.run(&["status"], None));
    assert!(status.contains("staged_tx: 0"), "{status}");
}

#[test]
fn exec_undo_reverts_the_whole_program() {
    let repo = TestRepo::new("exec-undo");
    repo.write("a.txt", "one\ntwo\n");
    repo.write("b.txt", "red\ngreen\n");

    let program = "\
replace {
  file a.txt
  line
  where|one
  with|ONE
}

delete {
  file b.txt
  line
  where|green
}
";
    assert_eq!(repo.run(&["exec"], Some(program)).status.code(), Some(0));
    let staged = stdout_str(&repo.run(&["status"], None));
    assert!(staged.contains("staged_tx: 1"), "{staged}");

    assert_eq!(repo.run(&["undo"], None).status.code(), Some(0));
    let after = stdout_str(&repo.run(&["status"], None));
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
    let help = stdout_str(&out);
    let forms = [
        "  replace {\n    file PATH\n    TARGET\n    with|TEXT\n  }\n",
        "  delete {\n    file PATH\n    TARGET\n  }\n",
        "  insert {\n    file PATH\n    PLACE\n    with|TEXT\n  }\n",
        "  move {\n    file PATH\n    TARGET\n    to file PATH\n    to PLACE\n  }\n",
        "  sub {\n    file PATH\n    SCOPE\n    find|PATTERN\n    with|TEXT\n    expect N\n  }\n",
    ];
    for form in forms {
        assert!(help.contains(form), "{form}\n{help}");
    }
    assert!(help.contains("<<'TX'"), "{help}");
    assert!(!help.contains('\u{1b}'));
    let options = help.find("--intent").expect("options listed");
    let notation = help
        .find("A program is one or more statements")
        .expect("reference printed");
    assert!(options < notation, "{help}");

    let top = stdout_str(&repo.run(&["--help"], None));
    assert!(top.contains("tx exec"), "{top}");
    assert!(
        top.contains(
            "Program verbs: replace, delete, insert, move, sub. tx exec --help prints the notation.\n"
        ),
        "{top}"
    );
    assert!(
        !top.contains("A program is one or more statements"),
        "{top}"
    );
}

#[test]
fn removed_single_edit_subcommands_fail_as_unknown() {
    let repo = TestRepo::new("removed-cmds");
    repo.write("a.txt", "one\n");

    for name in ["replace", "insert", "delete", "move", "sub"] {
        let out = repo.run(&[name, "a.txt"], None);
        assert_eq!(out.status.code(), Some(2), "{name}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("unrecognized subcommand"),
            "{name}: {stderr}"
        );
        assert!(stdout_str(&out).is_empty(), "{name}");
    }

    let top = stdout_str(&repo.run(&["--help"], None));
    assert!(top.contains("tx batch"), "{top}");
    for name in ["replace", "insert", "delete", "move", "sub"] {
        assert!(!top.contains(&format!("tx {name} ")), "{name}: {top}");
    }
    assert_eq!(repo.read("a.txt"), "one\n");
}

#[test]
fn exec_with_two_failing_statements_prints_both_blocks_and_exits_2() {
    let repo = TestRepo::new("exec-two-failures");
    repo.write("a.txt", "one\ntwo\n");

    let program = "\
delete {
  file a.txt
  line
  where|zulu
}

delete {
  file a.txt
  line
  where|yankee
}
";
    let out = repo.run(&["exec"], Some(program));
    assert_eq!(out.status.code(), Some(2), "{}", stdout_str(&out));
    let text = stdout_str(&out);
    let expected = [
        "error: `where|zulu` locates no line of a.txt@v1",
        " --> program:4",
        "  |",
        "4 |   where|zulu",
        "  |         ^^^^ no line contains this text",
        "note: the text is literal and case-sensitive",
        "help: write text that one line of the file contains",
        "",
        "error: `where|yankee` locates no line of a.txt@v1",
        "  --> program:10",
        "   |",
        "10 |   where|yankee",
        "   |         ^^^^^^ no line contains this text",
        "note: the text is literal and case-sensitive",
        "help: write text that one line of the file contains",
        "",
        "error: program rejected with 2 errors; nothing staged",
        "",
    ]
    .join("\n");
    assert_eq!(text, expected);
    assert!(!text.contains('\u{1b}'), "{text}");

    let status = stdout_str(&repo.run(&["status"], None));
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
        Some(&replace_line_program("notes.txt@v1", 2, "two", &["TWO"])),
    );
    assert_eq!(edit.status.code(), Some(0));

    // The harness runs the hook from a subdirectory; --root still names the workspace.
    let payload = stop_hook_payload("Stop", &repo.dir.join("sub"));
    let out = repo.run(&["hook"], Some(&payload));
    assert_eq!(out.status.code(), Some(0));
    assert!(
        stdout_str(&out).contains(r#""decision":"block""#),
        "{}",
        stdout_str(&out)
    );
    assert_eq!(repo.run(&["shutdown"], None).status.code(), Some(0));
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
    for (actor, line, anchor, text) in [("bob", 2, "two", "TWO"), ("alice", 3, "three", "THREE")] {
        let program = replace_line_program("a.txt@v1", line, anchor, &[text]);
        let edit = repo.run_with_env(&["exec"], Some(&program), &[("TX_AGENT", actor)]);
        assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));
    }

    let refused = repo.run_with_env(&["commit", "a.txt"], None, &[("TX_AGENT", "alice")]);
    assert_eq!(refused.status.code(), Some(3), "{}", stdout_str(&refused));
    assert!(
        stdout_str(&refused).contains("by bob"),
        "{}",
        stdout_str(&refused)
    );
    assert_eq!(repo.read("a.txt"), "one\ntwo\nthree\n");

    let all = repo.run_with_env(
        &["commit", "--all", "a.txt"],
        None,
        &[("TX_AGENT", "alice")],
    );
    assert_eq!(all.status.code(), Some(0), "{}", stdout_str(&all));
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
    let program = replace_line_program("a.txt@v1", 2, "two", &["TWO"]);
    let edit = repo.run_with_env(&["exec"], Some(&program), &session);
    assert_eq!(edit.status.code(), Some(0), "{}", stdout_str(&edit));
    let log = repo.run(&["log"], None);
    assert!(
        stdout_str(&log).contains("session-c017233c"),
        "{}",
        stdout_str(&log)
    );

    // The Stop check counts only the edits of its own session.
    let payload = stop_hook_payload("Stop", &repo.dir);
    let own = repo.run_with_env(&["hook"], Some(&payload), &session);
    assert!(stdout_str(&own).contains("a.txt"), "{}", stdout_str(&own));
    let other = repo.run_with_env(
        &["hook"],
        Some(&payload),
        &[(
            "CLAUDE_CODE_SESSION_ID",
            "ffff0000-0000-0000-0000-000000000000",
        )],
    );
    assert!(stdout_str(&other).is_empty(), "{}", stdout_str(&other));
    let unnamed = repo.run(&["hook"], Some(&payload));
    assert!(stdout_str(&unnamed).is_empty(), "{}", stdout_str(&unnamed));
}
