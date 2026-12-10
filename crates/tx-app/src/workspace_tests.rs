use super::*;
use crate::find::{FIND_CUT_MARK, FIND_LEAD_CONTEXT, FIND_TEXT_CAP};
use std::sync::{Arc, Mutex};

type MemDisk = Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>;

/// Pure in-memory `FileStore` for fast, zero-disk tests.
struct MemFileStore {
    files: MemDisk,
    fingerprint: Option<&'static str>,
}

impl MemFileStore {
    fn with_files(entries: &[(&str, &str)]) -> (Self, MemDisk) {
        let mut map = BTreeMap::new();
        for (path, content) in entries {
            map.insert(PathBuf::from(path), content.as_bytes().to_vec());
        }
        let shared = Arc::new(Mutex::new(map));
        (
            Self {
                files: Arc::clone(&shared),
                fingerprint: None,
            },
            shared,
        )
    }
}

impl FileStore for MemFileStore {
    fn root_display(&self) -> String {
        "/mem".into()
    }

    fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
        if raw.contains("..") {
            return Err(format!("path '{raw}' escapes workspace root"));
        }
        Ok(PathBuf::from(raw.trim_start_matches('/')))
    }

    fn exists(&self, rel: &Path) -> bool {
        self.files.lock().unwrap().contains_key(rel)
    }

    fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
        self.files
            .lock()
            .unwrap()
            .get(rel)
            .cloned()
            .ok_or_else(|| format!("missing {}", rel.display()))
    }

    fn fingerprint(&self, _rel: &Path) -> Option<String> {
        self.fingerprint.map(str::to_string)
    }

    fn read_bytes_capped(
        &self,
        rel: &Path,
        max_bytes: usize,
        nul_sniff_bytes: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let guard = self.files.lock().unwrap();
        let Some(bytes) = guard.get(rel) else {
            return Err(format!("missing {}", rel.display()));
        };
        if bytes.len() > max_bytes {
            return Ok(None);
        }
        let sniff_len = bytes.len().min(nul_sniff_bytes);
        if bytes[..sniff_len].contains(&0) {
            return Ok(None);
        }
        Ok(Some(bytes.clone()))
    }

    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
        self.files
            .lock()
            .unwrap()
            .insert(rel.to_path_buf(), bytes.to_vec());
        Ok(())
    }

    fn list_files(&self, _search_roots: &[PathBuf]) -> Vec<PathBuf> {
        self.files.lock().unwrap().keys().cloned().collect()
    }
}

fn workspace_with_files(entries: &[(&str, &str)]) -> Workspace<MemFileStore> {
    let (store, _) = MemFileStore::with_files(entries);
    Workspace::new(store)
}

#[test]
fn concurrent_100_agents_non_overlapping_rebase_cleanly() {
    let content = (1..=100)
        .map(|idx| format!("item_{idx} = {idx}"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let (store, _) = MemFileStore::with_files(&[("data.py", &content)]);
    let mut ws = Workspace::new(store);

    let _ = ws.peek("data.py", Some(1), Some(100), None, "init");

    for idx in 1..=100 {
        let op = replace_line(
            "data.py",
            1,
            idx,
            &format!("item_{idx} ="),
            &format!("# updated by agent-{idx}\nitem_{idx} = {}", idx * 10),
        );
        let (resp, _) = ws.exec(&op, &format!("agent-{idx}"), "update", false);
        assert_eq!(resp.exit_code, 0, "agent-{idx} failed: {}", resp.output);
    }

    let buf = &ws.buffers[Path::new("data.py")];
    assert_eq!(buf.lines.len(), 200);
    assert_eq!(buf.version, 101);
    assert_eq!(buf.lines[0], "# updated by agent-1");
    assert_eq!(buf.lines[199], "item_100 = 1000");
}

#[test]
fn atomic_program_rolls_back_on_second_statement_conflict() {
    let (store, _) =
        MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "alpha\nbeta\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "one", "ONE"),
        replace_line("b.txt", 1, 1, "WRONG_CHECKSUM", "ALPHA"),
    ]);
    let (resp, _) = ws.exec(&ops, "agent-1", "bad program", false);
    assert_eq!(resp.exit_code, 2);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines[0], "one");
}

#[test]
fn undo_and_commit_preserve_disk_boundary() {
    let (store, disk) = MemFileStore::with_files(&[("app.py", "def f():\n    return 1\n")]);
    let mut ws = Workspace::new(store);
    let op = "replace {\n  file { app.py }\n  target { block indent }\n  where { def f(): }\n  with {\n    def f():\n        return 2\n  }\n}\n";
    let (resp, _) = ws.exec(op, "agent-1", "return 2", false);
    assert_eq!(resp.exit_code, 0);

    assert_eq!(
        disk.lock().unwrap()[Path::new("app.py")],
        b"def f():\n    return 1\n"
    );

    let (undo_resp, _) = ws.undo(None, "agent-1");
    assert_eq!(undo_resp.exit_code, 0);
    assert_eq!(ws.buffers[Path::new("app.py")].lines[1], "    return 1");
}

#[test]
fn filter_log_diff_and_agents_by_actor() {
    let (store, _) = MemFileStore::with_files(&[("main.py", "a = 1\nb = 2\n")]);
    let mut ws = Workspace::new(store);

    let op_a = replace_line("main.py", 1, 1, "a = 1", "a = 10");
    let op_b = replace_line("main.py", 1, 2, "b = 2", "b = 20");
    assert_eq!(ws.exec(&op_a, "agent-a", "change a", false).0.exit_code, 0);
    assert_eq!(ws.exec(&op_b, "agent-b", "change b", false).0.exit_code, 0);

    let agents_resp = ws.agents(false);
    assert!(agents_resp.output.contains("agent-a"));
    assert!(agents_resp.output.contains("agent-b"));

    let diff_a = ws.diff(None, None, Some("agent-a"));
    assert!(diff_a.output.contains("+a = 10"));
    assert!(!diff_a.output.contains("+b = 20"));

    let log_b = ws.log(10, false, Some("agent-b"));
    assert!(log_b.output.contains("change b"));
    assert!(!log_b.output.contains("change a"));

    let log_missing = ws.log(10, false, Some("agent-z"));
    assert!(log_missing.output.contains("no transactions"));
}

#[test]
fn partial_commit_leaves_other_staged_tx_staged() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "alpha\n")]);
    let mut ws = Workspace::new(store);
    let op_a = replace_line("a.txt", 1, 1, "one", "ONE");
    let op_b = replace_line("b.txt", 1, 1, "alpha", "ALPHA");
    assert_eq!(ws.exec(&op_a, "agent-a", "edit a", false).0.exit_code, 0);
    assert_eq!(ws.exec(&op_b, "agent-b", "edit b", false).0.exit_code, 0);

    let (commit_resp, _) = ws.commit(&["a.txt".into()], "human", true, false);
    assert_eq!(commit_resp.exit_code, 0);
    assert_eq!(ws.tx_log[0].status, TxStatus::Committed);
    assert_eq!(ws.tx_log[1].status, TxStatus::Staged);
    assert_eq!(disk.lock().unwrap()[Path::new("a.txt")], b"ONE\n");
    assert_eq!(disk.lock().unwrap()[Path::new("b.txt")], b"alpha\n");
}

#[test]
fn commit_aborts_with_stale_when_disk_changed_externally() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "alpha\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "one", "ONE"),
        replace_line("b.txt", 1, 1, "alpha", "ALPHA"),
    ]);
    assert_eq!(ws.exec(&ops, "agent-a", "edit both", false).0.exit_code, 0);

    disk.lock()
        .unwrap()
        .insert(PathBuf::from("b.txt"), b"external\n".to_vec());

    let (commit_resp, _) = ws.commit(&["a.txt".into(), "b.txt".into()], "human", true, false);
    assert_eq!(commit_resp.exit_code, 4);
    assert!(commit_resp.output.contains("STALE b.txt"));
    assert_eq!(disk.lock().unwrap()[Path::new("a.txt")], b"one\n");
    assert_eq!(disk.lock().unwrap()[Path::new("b.txt")], b"external\n");
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
}

#[test]
fn reload_invalidates_staged_txs_for_reloaded_file() {
    let (store, disk) = MemFileStore::with_files(&[("notes.txt", "line1\nline2\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("notes.txt", 1, 1, "line1", "edited");
    assert_eq!(ws.exec(&op, "agent-a", "edit", false).0.exit_code, 0);

    disk.lock()
        .unwrap()
        .insert(PathBuf::from("notes.txt"), b"fresh\n".to_vec());
    let (reload_resp, reload_events) = ws.reload(&["notes.txt".into()]);
    assert_eq!(reload_resp.exit_code, 0);
    assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
    assert!(matches!(
        reload_events.as_slice(),
        [Event::TxReverted { tx_id: 1, .. }]
    ));

    let (undo_resp, _) = ws.undo(None, "human");
    assert_eq!(undo_resp.exit_code, 3);
    assert_eq!(ws.buffers[Path::new("notes.txt")].lines, vec!["fresh"]);
}

/// The `with` field of a statement, with one value line for each line of `text`.
fn with_lines(text: &str) -> String {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let lines: Vec<&str> = text.split('\n').collect();
    if let [only] = lines[..]
        && !only.is_empty()
        && !only.contains(['{', '}'])
    {
        return format!("  with {{ {only} }}\n");
    }
    let mut out = String::from("  with {\n");
    for line in lines {
        if line.is_empty() {
            out.push('\n');
        } else {
            let _ = writeln!(out, "    {line}");
        }
    }
    out.push_str("  }\n");
    out
}

/// A statement that replaces lines `start..end` of `path`, read at `version`.
fn replace_lines(
    path: &str,
    version: u64,
    start: usize,
    end: usize,
    first: &str,
    last: &str,
    text: &str,
) -> String {
    format!(
        "replace {{\n  file {{ {path}@v{version} }}\n  target {{ lines {start}..{end} }}\n  first {{ {first} }}\n  last {{ {last} }}\n{}}}\n",
        with_lines(text)
    )
}

/// A statement that replaces one line of `path`, read at `version`.
fn replace_line(path: &str, version: u64, line: usize, anchor: &str, text: &str) -> String {
    replace_lines(path, version, line, line, anchor, anchor, text)
}

/// A statement that deletes lines `start..end` of `path`, read at `version`.
fn delete_lines(
    path: &str,
    version: u64,
    start: usize,
    end: usize,
    first: &str,
    last: &str,
) -> String {
    format!(
        "delete {{\n  file {{ {path}@v{version} }}\n  target {{ lines {start}..{end} }}\n  first {{ {first} }}\n  last {{ {last} }}\n}}\n"
    )
}

/// A statement that inserts `text` at `place` in `path`. A `place` with a
/// locator closes its own field: `after line }\n  where { x`.
fn insert_at(path: &str, place: &str, text: &str) -> String {
    format!(
        "insert {{\n  file {{ {path} }}\n  place {{ {place} }}\n{}}}\n",
        with_lines(text)
    )
}

/// One program from `statements`, with one empty line between them.
fn program(statements: &[String]) -> String {
    statements.join("\n")
}

#[test]
fn undo_rejects_when_newer_committed_tx_modified_shared_file() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);

    let tx_one_ops = program(&[
        replace_line("a.txt", 1, 1, "one", "ONE\nEXTRA"),
        replace_line("b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&tx_one_ops, "agent-a", "tx1", false).0.exit_code, 0);
    assert_eq!(
        ws.buffers[Path::new("a.txt")].lines,
        vec!["ONE", "EXTRA", "two"]
    );

    let tx_two_op = replace_lines("a.txt", 2, 1, 2, "ONE", "EXTRA", "FINAL");
    assert_eq!(ws.exec(&tx_two_op, "agent-b", "tx2", false).0.exit_code, 0);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["FINAL", "two"]);

    let (commit_resp, _) = ws.commit(&["a.txt".into()], "human", true, false);
    assert_eq!(commit_resp.exit_code, 0);
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
    assert_eq!(ws.tx_log[1].status, TxStatus::Committed);

    let (undo_resp, undo_events) = ws.undo(None, "agent-b");
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["FINAL", "two"]);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["B"]);
    assert_eq!(undo_resp.exit_code, 3);
    assert!(undo_events.is_empty());
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
}

#[test]
fn partial_reload_rejects_multi_file_staged_tx_and_prevents_undo_corruption() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);

    let tx_one_op = replace_line("a.txt", 1, 1, "one", "ONE\nEXTRA");
    assert_eq!(ws.exec(&tx_one_op, "agent-a", "tx1", false).0.exit_code, 0);

    let tx_two_ops = program(&[
        replace_lines("a.txt", 2, 1, 2, "ONE", "EXTRA", "FINAL"),
        replace_line("b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&tx_two_ops, "agent-b", "tx2", false).0.exit_code, 0);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["FINAL", "two"]);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["B"]);

    let (reload_resp, reload_events) = ws.reload(&["b.txt".into()]);
    let (first_undo, _) = ws.undo(None, "agent-b");
    assert_eq!(
        ws.buffers[Path::new("a.txt")].lines,
        vec!["ONE", "EXTRA", "two"]
    );
    assert_eq!(reload_resp.exit_code, 3);
    assert!(reload_events.is_empty());
    assert_eq!(first_undo.exit_code, 0);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["b"]);
    assert_eq!(ws.tx_log[1].status, TxStatus::Reverted);

    let (second_undo, _) = ws.undo(None, "agent-a");
    assert_eq!(second_undo.exit_code, 0);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["one", "two"]);
    assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
}

#[test]
fn reload_of_all_files_in_multi_file_staged_tx_reverts_cleanly() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);

    let tx_one_op = replace_line("a.txt", 1, 1, "one", "ONE\nEXTRA");
    assert_eq!(ws.exec(&tx_one_op, "agent-a", "tx1", false).0.exit_code, 0);
    let tx_two_ops = program(&[
        replace_lines("a.txt", 2, 1, 2, "ONE", "EXTRA", "FINAL"),
        replace_line("b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&tx_two_ops, "agent-b", "tx2", false).0.exit_code, 0);

    let (reload_resp, reload_events) = ws.reload(&["a.txt".into(), "b.txt".into()]);
    assert_eq!(reload_resp.exit_code, 0);
    assert_eq!(reload_events.len(), 2);
    assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
    assert_eq!(ws.tx_log[1].status, TxStatus::Reverted);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["one", "two"]);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["b"]);
}

#[test]
fn reload_deleted_dirty_file_evicts_buffer_reverts_tx_and_unblocks_commit() {
    let (store, disk) = MemFileStore::with_files(&[("app.txt", "alpha\nbeta\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("app.txt", 1, 1, "alpha", "ALPHA");
    assert_eq!(ws.exec(&op, "agent-a", "edit app", false).0.exit_code, 0);

    disk.lock().unwrap().remove(Path::new("app.txt"));

    let (reload_resp, reload_events) = ws.reload(&["app.txt".into()]);
    assert_eq!(reload_resp.exit_code, 0);
    assert!(
        reload_resp.output.contains("removed 1 deleted"),
        "unexpected reload output: {:?}",
        reload_resp.output
    );
    assert!(
        !ws.buffers.contains_key(Path::new("app.txt")),
        "deleted buffer should be evicted"
    );
    assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
    assert!(matches!(
        reload_events.as_slice(),
        [Event::TxReverted { tx_id: 1, .. }]
    ));

    let (commit_resp, _) = ws.commit(&[], "human", true, false);
    assert_eq!(
        commit_resp.exit_code, 0,
        "commit should succeed after reloading deleted file: {}",
        commit_resp.output
    );
}

#[test]
fn ensure_loaded_deleted_dirty_file_does_not_suggest_tx_commit() {
    let (store, disk) = MemFileStore::with_files(&[("app.txt", "alpha\nbeta\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("app.txt", 1, 1, "alpha", "ALPHA");
    assert_eq!(ws.exec(&op, "agent-a", "edit app", false).0.exit_code, 0);

    disk.lock().unwrap().remove(Path::new("app.txt"));

    let (code, msg) = ws
        .ensure_loaded(Path::new("app.txt"))
        .expect_err("deleted dirty file should be stale");
    assert_eq!(code, 4);
    assert!(
        msg.contains("run `tx reload app.txt`"),
        "expected reload hint, got: {msg:?}"
    );
    assert!(
        !msg.contains("or `tx commit`"),
        "deleted file STALE error must not suggest tx commit: {msg:?}"
    );
}

#[test]
fn reload_all_evicts_deleted_dirty_file_and_reloads_remaining() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut ws = Workspace::new(store);
    assert_eq!(
        ws.exec(
            &replace_line("a.txt", 1, 1, "one", "ONE"),
            "agent-a",
            "edit a",
            false
        )
        .0
        .exit_code,
        0
    );
    assert_eq!(
        ws.exec(
            &replace_line("b.txt", 1, 1, "two", "TWO"),
            "agent-b",
            "edit b",
            false
        )
        .0
        .exit_code,
        0
    );

    disk.lock().unwrap().remove(Path::new("a.txt"));
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("b.txt"), b"fresh\n".to_vec());

    let (reload_resp, reload_events) = ws.reload(&[]);
    assert_eq!(reload_resp.exit_code, 0);
    assert_eq!(
        reload_resp.output,
        "RELOADED 1 buffers from disk (removed 1 deleted)\n"
    );
    assert!(!ws.buffers.contains_key(Path::new("a.txt")));
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["fresh"]);
    assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
    assert_eq!(ws.tx_log[1].status, TxStatus::Reverted);
    assert_eq!(reload_events.len(), 2);
}

#[test]
fn reload_invalid_utf8_file_returns_exit_three_without_mutating_state() {
    let (store, disk) = MemFileStore::with_files(&[("app.txt", "hello\n")]);
    let mut ws = Workspace::new(store);
    assert_eq!(
        ws.exec(
            &replace_line("app.txt", 1, 1, "hello", "HELLO"),
            "agent-a",
            "edit",
            false
        )
        .0
        .exit_code,
        0
    );

    disk.lock()
        .unwrap()
        .insert(PathBuf::from("app.txt"), vec![0xff, 0xfe]);

    let (reload_resp, reload_events) = ws.reload(&["app.txt".into()]);
    assert_eq!(reload_resp.exit_code, 3);
    assert!(
        reload_resp.output.contains("not valid UTF-8"),
        "unexpected error output: {:?}",
        reload_resp.output
    );
    assert!(reload_events.is_empty());
    assert_eq!(ws.buffers[Path::new("app.txt")].lines, vec!["HELLO"]);
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
}

#[test]
fn reload_explicit_nonexistent_unbuffered_path_returns_exit_three() {
    let (store, _) = MemFileStore::with_files(&[("app.txt", "hello\n")]);
    let mut ws = Workspace::new(store);

    let (reload_resp, reload_events) = ws.reload(&["missing.txt".into()]);
    assert_eq!(reload_resp.exit_code, 3);
    assert!(
        reload_resp.output.contains("cannot read missing.txt"),
        "unexpected error output: {:?}",
        reload_resp.output
    );
    assert!(reload_events.is_empty());
}

#[test]
fn reload_deleted_file_in_multi_file_staged_tx_respects_partial_reload_protection() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "one", "ONE"),
        replace_line("b.txt", 1, 1, "two", "TWO"),
    ]);
    assert_eq!(ws.exec(&ops, "agent-a", "multi", false).0.exit_code, 0);

    disk.lock().unwrap().remove(Path::new("a.txt"));

    let (partial_resp, partial_events) = ws.reload(&["a.txt".into()]);
    assert_eq!(partial_resp.exit_code, 3);
    assert!(partial_resp.output.contains("cannot partially reload"));
    assert!(partial_events.is_empty());
    assert!(ws.buffers.contains_key(Path::new("a.txt")));
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);

    let (full_resp, full_events) = ws.reload(&["a.txt".into(), "b.txt".into()]);
    assert_eq!(full_resp.exit_code, 0);
    assert_eq!(
        full_resp.output,
        "RELOADED 1 buffers from disk (removed 1 deleted)\n"
    );
    assert!(!ws.buffers.contains_key(Path::new("a.txt")));
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["two"]);
    assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
    assert!(matches!(
        full_events.as_slice(),
        [Event::TxReverted { tx_id: 1, .. }]
    ));
}

#[test]
fn reload_unreadable_file_returns_exit_three() {
    use crate::store::OsFileStore;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIR_SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let root =
        std::env::temp_dir().join(format!("tx-reload-unreadable-{}-{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create temp dir");
    fs::write(root.join("app.txt"), b"hello\n").expect("write file");

    let store = OsFileStore::new(&root).expect("init store");
    let mut ws = Workspace::new(store);
    assert_eq!(
        ws.exec(
            &replace_line("app.txt", 1, 1, "hello", "HELLO"),
            "agent-a",
            "edit",
            false
        )
        .0
        .exit_code,
        0
    );

    // Replace file with a directory so `exists()` is true while `read_bytes()` fails.
    fs::remove_file(root.join("app.txt")).expect("remove file");
    fs::create_dir(root.join("app.txt")).expect("create dir at file path");

    let (reload_resp, reload_events) = ws.reload(&["app.txt".into()]);
    let _ = fs::remove_dir_all(&root);

    assert_eq!(reload_resp.exit_code, 3);
    assert!(
        reload_resp.output.contains("cannot read app.txt"),
        "unexpected error output: {:?}",
        reload_resp.output
    );
    assert!(reload_events.is_empty());
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
}

#[test]
fn undo_succeeds_after_newer_committed_tx_on_unrelated_file() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);

    let tx_one_op = replace_line("a.txt", 1, 1, "one", "ONE\nEXTRA");
    assert_eq!(ws.exec(&tx_one_op, "agent-a", "tx1", false).0.exit_code, 0);
    let tx_two_op = replace_line("b.txt", 1, 1, "b", "B");
    assert_eq!(ws.exec(&tx_two_op, "agent-b", "tx2", false).0.exit_code, 0);
    assert_eq!(
        ws.commit(&["b.txt".into()], "human", true, false)
            .0
            .exit_code,
        0
    );
    assert_eq!(ws.tx_log[1].status, TxStatus::Committed);

    let (undo_resp, _) = ws.undo(None, "agent-a");
    assert_eq!(undo_resp.exit_code, 0);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["one", "two"]);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["B"]);
    assert_eq!(ws.tx_log[0].status, TxStatus::Reverted);
}

#[test]
fn undo_rejects_after_clean_committed_file_reloaded_externally() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);

    let tx_one_ops = program(&[
        replace_line("a.txt", 1, 1, "one", "ONE\nEXTRA"),
        replace_line("b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&tx_one_ops, "agent-a", "tx1", false).0.exit_code, 0);
    assert_eq!(
        ws.commit(&["a.txt".into()], "human", true, false)
            .0
            .exit_code,
        0
    );
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);

    disk.lock()
        .unwrap()
        .insert(PathBuf::from("a.txt"), b"EXTERNAL\n".to_vec());
    assert_eq!(
        ws.peek("a.txt", Some(1), Some(10), None, "human")
            .0
            .exit_code,
        0
    );
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["EXTERNAL"]);

    let (undo_resp, undo_events) = ws.undo(None, "agent-a");
    assert_eq!(undo_resp.exit_code, 3);
    assert!(undo_events.is_empty());
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["EXTERNAL"]);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["B"]);
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
}

#[test]
fn export_tar_rejects_path_escape() {
    let (store, disk) = MemFileStore::with_files(&[("file.txt", "hello\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("file.txt", 1, 1, "hello", "world");
    assert_eq!(ws.exec(&op, "agent-a", "edit", false).0.exit_code, 0);

    let bad_resp = ws.export_tar("../escape.tar.gz", None);
    assert_eq!(bad_resp.exit_code, 3);
    assert!(bad_resp.output.contains("escapes workspace root"));

    let ok_resp = ws.export_tar("patches.tar.gz", None);
    assert_eq!(ok_resp.exit_code, 0);
    assert_ne!(disk.lock().unwrap()[Path::new("patches.tar.gz")].len(), 0);
}

#[test]
fn export_tar_refuses_to_overwrite_existing_file_or_buffer() {
    let (store, disk) = MemFileStore::with_files(&[("b.txt", "b1\n"), ("keep.txt", "keep\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("b.txt", 1, 1, "b1", "B1\n");
    assert_eq!(ws.exec(&op, "agent-a", "edit", false).0.exit_code, 0);

    for target in ["b.txt", "keep.txt"] {
        let before = disk.lock().unwrap()[Path::new(target)].clone();
        let resp = ws.export_tar(target, None);
        assert_eq!(resp.exit_code, 3, "{target}");
        assert!(resp.output.contains("already exists"), "{target}");
        assert_eq!(disk.lock().unwrap()[Path::new(target)], before, "{target}");
    }
    assert_eq!(ws.export_tar("new.tar.gz", None).exit_code, 0);
}

#[test]
fn insert_into_empty_file_succeeds() {
    let (store, _) = MemFileStore::with_files(&[("empty.txt", "")]);
    let mut ws = Workspace::new(store);
    let op = insert_at("empty.txt", "before first line", "first line\nsecond line");
    let (resp, _) = ws.exec(&op, "agent-a", "populate empty", false);
    assert_eq!(resp.exit_code, 0, "insert failed: {}", resp.output);
    assert_eq!(
        ws.buffers[Path::new("empty.txt")].lines,
        vec!["first line", "second line"]
    );
}

#[test]
fn insert_into_emptied_buffer_keeps_the_style_of_the_file_on_disk() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "a\nb\n")]);
    let mut ws = Workspace::new(store);
    let (resp, _) = ws.exec(
        &delete_lines("a.txt", 1, 1, 2, "a", "b"),
        "agent-a",
        "empty it",
        false,
    );
    assert_eq!(resp.exit_code, 0, "delete failed: {}", resp.output);
    let refill = insert_at("a.txt", "before first line", "x\ny");
    let (resp, _) = ws.exec(&refill, "agent-a", "refill", false);
    assert_eq!(resp.exit_code, 0, "insert failed: {}", resp.output);

    let (resp, _) = ws.commit(&[], "agent-a", true, false);
    assert_eq!(resp.exit_code, 0, "commit: {}", resp.output);
    assert_eq!(disk.lock().unwrap()[Path::new("a.txt")], b"x\ny\n");
}

#[test]
fn insert_into_empty_file_writes_lf_lines_and_undo_restores_it() {
    let (store, disk) = MemFileStore::with_files(&[("lf.txt", ""), ("undo.txt", "")]);
    let mut ws = Workspace::new(store);

    let op = insert_at("lf.txt", "before first line", "first line\nsecond line");
    let (resp, _) = ws.exec(&op, "agent-a", "populate empty file", false);
    assert_eq!(resp.exit_code, 0, "insert failed: {}", resp.output);

    let (commit_resp, _) = ws.commit(&[], "agent-a", true, false);
    assert_eq!(commit_resp.exit_code, 0, "commit: {}", commit_resp.output);
    assert_eq!(
        disk.lock().unwrap()[Path::new("lf.txt")],
        b"first line\nsecond line\n"
    );

    let undo_op = insert_at("undo.txt", "before first line", "first line\nsecond line");
    let (insert_resp, _) = ws.exec(&undo_op, "agent-a", "insert before undo", false);
    assert_eq!(
        insert_resp.exit_code, 0,
        "insert failed: {}",
        insert_resp.output
    );
    let (undo_resp, _) = ws.undo(None, "agent-a");
    assert_eq!(undo_resp.exit_code, 0, "undo failed: {}", undo_resp.output);
    let (undo_commit, _) = ws.commit(&[], "agent-a", true, false);
    assert_eq!(
        undo_commit.exit_code, 0,
        "commit failed: {}",
        undo_commit.output
    );
    assert_eq!(disk.lock().unwrap()[Path::new("undo.txt")], b"");
}

fn find_output(files: &[(&str, &str)], pattern: &str, max: usize) -> String {
    let (store, _) = MemFileStore::with_files(files);
    let mut ws = Workspace::new(store);
    let (resp, _) = ws.find(pattern, &[], max, "agent-a");
    assert_eq!(resp.exit_code, 0, "find failed: {}", resp.output);
    resp.output
}

#[test]
fn find_groups_hits_under_one_header_per_file() {
    let out = find_output(
        &[
            ("a.py", "x = needle\ny = 2\nz = needle\n"),
            ("b.py", "nothing here\n"),
            ("c.py", "needle\n"),
        ],
        "needle",
        20,
    );
    assert_eq!(
        out,
        "a.py@v1\n1:x = needle\n3:z = needle\nc.py@v1\n1:needle\n"
    );
}

#[test]
fn find_header_shows_staged_buffer_version() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n"), ("b.txt", "two\n")]);
    let mut ws = Workspace::new(store);
    let op = insert_at("a.txt", "before first line", "zero");
    let (edit_resp, _) = ws.exec(&op, "agent-a", "stage", false);
    assert_eq!(
        edit_resp.exit_code, 0,
        "insert failed: {}",
        edit_resp.output
    );

    let (resp, _) = ws.find("two|zero", &[], 20, "agent-a");
    assert_eq!(resp.output, "a.txt@v2\n1:zero\n3:two\nb.txt@v1\n1:two\n");
}

#[test]
fn find_trims_indentation_and_trailing_whitespace() {
    let out = find_output(
        &[("a.py", "def f():\n\t    return needle  \n")],
        "needle",
        20,
    );
    assert_eq!(out, "a.py@v1\n2:return needle\n");
}

#[test]
fn find_keeps_line_at_cap_whole() {
    let line = format!("needle{}", "x".repeat(FIND_TEXT_CAP - 6));
    let out = find_output(&[("a.txt", &line)], "needle", 20);
    assert_eq!(out, format!("a.txt@v1\n1:{line}\n"));
    assert!(!out.contains(FIND_CUT_MARK));
}

#[test]
fn find_clips_long_line_with_early_match() {
    let line = format!("    needle{}", "x".repeat(500));
    let out = find_output(&[("a.txt", &line)], "needle", 20);
    let expected = format!("needle{}", "x".repeat(FIND_TEXT_CAP - 6));
    assert_eq!(out, format!("a.txt@v1\n1:{expected}...\n"));
}

#[test]
fn find_clips_long_line_around_far_match() {
    let line = format!("{}needle{}", "a".repeat(1000), "b".repeat(1000));
    let out = find_output(&[("a.txt", &line)], "needle", 20);
    let expected = format!(
        "{}needle{}",
        "a".repeat(FIND_LEAD_CONTEXT),
        "b".repeat(FIND_TEXT_CAP - FIND_LEAD_CONTEXT - 6)
    );
    assert_eq!(out, format!("a.txt@v1\n1:...{expected}...\n"));
}

#[test]
fn find_clips_far_match_near_line_end_without_trailing_mark() {
    let line = format!("{}needle tail", "a".repeat(1000));
    let out = find_output(&[("a.txt", &line)], "needle", 20);
    let expected = format!("{}needle tail", "a".repeat(FIND_LEAD_CONTEXT));
    assert_eq!(out, format!("a.txt@v1\n1:...{expected}\n"));
}

#[test]
fn find_clip_never_splits_multibyte_characters() {
    let early = format!("needle{}", "é".repeat(300));
    let out_early = find_output(&[("a.txt", &early)], "needle", 20);
    let expected_early = format!("needle{}", "é".repeat(FIND_TEXT_CAP - 6));
    assert_eq!(out_early, format!("a.txt@v1\n1:{expected_early}...\n"));

    let far = format!("{}needle{}", "日".repeat(300), "本".repeat(300));
    let out_far = find_output(&[("a.txt", &far)], "needle", 20);
    let expected_far = format!(
        "{}needle{}",
        "日".repeat(FIND_LEAD_CONTEXT),
        "本".repeat(FIND_TEXT_CAP - FIND_LEAD_CONTEXT - 6)
    );
    assert_eq!(out_far, format!("a.txt@v1\n1:...{expected_far}...\n"));
}

#[test]
fn find_does_not_clip_short_multibyte_line() {
    let line = "é".repeat(FIND_TEXT_CAP);
    assert!(line.len() > FIND_TEXT_CAP);
    let out = find_output(&[("a.txt", &line)], "é", 20);
    assert_eq!(out, format!("a.txt@v1\n1:{line}\n"));
}

#[test]
fn find_max_truncates_and_reports() {
    let files = [("a.txt", "hit 1\nhit 2\n"), ("b.txt", "hit 3\n")];
    let out = find_output(&files, "hit", 2);
    assert_eq!(
        out,
        "a.txt@v1\n1:hit 1\n2:hit 2\n... (more matches truncated; pass --max to see more)\n"
    );

    let exact = find_output(&files, "hit", 3);
    assert_eq!(exact, "a.txt@v1\n1:hit 1\n2:hit 2\nb.txt@v1\n1:hit 3\n");
}

#[test]
fn find_reports_zero_matches() {
    let out = find_output(&[("a.txt", "one\ntwo\n")], "absent", 20);
    assert_eq!(out, "0 matches\n");
}

#[test]
fn stats_tracks_peek_and_find_savings() {
    let content = (1..=50)
        .map(|idx| format!("line_{idx:02} = 'some payload text for line {idx:02}'"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let (store, _) = MemFileStore::with_files(&[("big.py", &content)]);
    let mut ws = Workspace::new(store);

    let (find_resp, find_events) = ws.find("line_10", &[], 20, "agent-a");
    assert_eq!(find_resp.exit_code, 0);
    assert!(matches!(
        find_events.as_slice(),
        [Event::StatsUpdated { .. }]
    ));

    let (peek_resp, peek_events) = ws.peek("big.py", Some(10), Some(12), None, "agent-a");
    assert_eq!(peek_resp.exit_code, 0);
    assert!(matches!(
        peek_events.as_slice(),
        [Event::Focus { .. }, Event::StatsUpdated { .. }]
    ));

    let summary = ws.metrics.summary(None);
    assert_eq!(summary.totals.finds, 1);
    assert_eq!(summary.totals.peeks, 1);
    assert_eq!(summary.totals.peek_full_file_bytes, content.len() as u64);
    assert_eq!(
        summary.totals.peek_bytes_returned,
        peek_resp.output.len() as u64
    );
    assert_eq!(
        summary.totals.input_bytes_saved,
        (content.len() - peek_resp.output.len()) as u64
    );
    assert!(summary.est_input_tokens_saved > 0);
}

#[test]
fn stats_tracks_replace_and_delete_savings() {
    let (store, _) = MemFileStore::with_files(&[(
        "src.txt",
        "alpha line with plenty of text\nbeta line with plenty of text\n",
    )]);
    let mut ws = Workspace::new(store);

    // Replace line 1: its 31 bytes, including '\n', are not echoed back.
    let replace_op = replace_line("src.txt", 1, 1, "alpha", "ALPHA");
    let (resp, events) = ws.exec(&replace_op, "agent-a", "replace", false);
    assert_eq!(resp.exit_code, 0);
    assert!(matches!(
        events.as_slice(),
        [Event::TxApplied { .. }, Event::StatsUpdated { .. }]
    ));
    assert_eq!(ws.metrics.summary(None).totals.output_bytes_saved, 31);

    // Delete line 2: its 30 bytes, including '\n', are not echoed back.
    let delete_op = delete_lines("src.txt", 2, 2, 2, "beta", "beta");
    assert_eq!(
        ws.exec(&delete_op, "agent-a", "delete", false).0.exit_code,
        0
    );
    assert_eq!(ws.metrics.summary(None).totals.output_bytes_saved, 61);
}

#[test]
fn stats_tracks_move_and_insert_savings() {
    let (store, _) = MemFileStore::with_files(&[
        ("src.txt", "gamma line with plenty of text\n"),
        ("dst.txt", "target anchor line\n"),
    ]);
    let mut ws = Workspace::new(store);

    // Move line 1 ("gamma line with plenty of text\n", 31 bytes): the removed
    // source line is not echoed back, so the move saves 31 bytes.
    let move_op = "move {\n  file { src.txt@v1 }\n  target { lines 1..1 }\n  first { gamma }\n  last { gamma }\n  to {\n    file { dst.txt }\n    place { after line }\n    where { target }\n  }\n}\n";
    assert_eq!(ws.exec(move_op, "agent-b", "move", false).0.exit_code, 0);
    assert_eq!(
        ws.metrics
            .summary(Some("agent-b"))
            .totals
            .output_bytes_saved,
        31
    );

    // Insert saves 0 bytes.
    let insert_op = insert_at("dst.txt", "after line }\n  where { target", "inserted");
    assert_eq!(
        ws.exec(&insert_op, "agent-b", "insert", false).0.exit_code,
        0
    );
    assert_eq!(
        ws.metrics
            .summary(Some("agent-b"))
            .totals
            .output_bytes_saved,
        31
    );
    assert_eq!(ws.metrics.summary(Some("agent-b")).totals.edits, 2);
}

#[test]
fn rejected_program_counts_reject_without_edit_credit() {
    let (store, _) =
        MemFileStore::with_files(&[("a.txt", "one long line\n"), ("b.txt", "two long line\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "one", "ONE"),
        replace_line("b.txt", 1, 1, "MISMATCH", "TWO"),
    ]);
    let (resp, _) = ws.exec(&ops, "agent-a", "should fail", false);
    assert_eq!(resp.exit_code, 2);
    let summary = ws.metrics.summary(None);
    assert_eq!(summary.totals.edits, 0);
    assert_eq!(summary.totals.output_bytes_saved, 0);
    assert_eq!(summary.totals.rejected_edits, 1);
    assert_eq!(summary.totals.input_bytes_spent, resp.output.len() as u64);
    assert_eq!(summary.by_actor["agent-a"].rejected_edits, 1);
}

fn checked_replace(version: u64, line: usize, anchor: &str, text: &str) -> String {
    replace_line("big.py", version, line, anchor, text)
}

#[test]
fn stats_nets_repeat_peeks_finds_and_edit_responses_against_first_peek() {
    let mut content = String::new();
    for idx in 1..=50 {
        let _ = writeln!(
            content,
            "line_{idx:02} = 'some payload text for line {idx:02}'"
        );
    }
    let (store, _) = MemFileStore::with_files(&[("big.py", &content)]);
    let mut ws = Workspace::new(store);

    let (first_peek, _) = ws.peek("big.py", Some(10), Some(12), None, "agent-a");
    let (second_peek, _) = ws.peek("big.py", Some(30), Some(34), None, "agent-a");
    let (find_resp, _) = ws.find("line_10", &[], 20, "agent-a");
    let edit_op = checked_replace(1, 10, "line_10", "line_10 = 'changed'");
    let (edit_resp, _) = ws.exec(&edit_op, "agent-a", "edit", false);
    assert_eq!(edit_resp.exit_code, 0, "{}", edit_resp.output);
    let stale_op = checked_replace(2, 40, "absent anchor text", "never applied");
    let (rejected, events) = ws.exec(&stale_op, "agent-a", "stale", false);
    assert_eq!(rejected.exit_code, 2, "{}", rejected.output);
    assert!(matches!(
        events.as_slice(),
        [Event::Conflict { .. }, Event::StatsUpdated { .. }]
    ));

    let summary = ws.metrics.summary(None);
    let saved = (content.len() - first_peek.output.len()) as u64;
    let spent = (second_peek.output.len()
        + find_resp.output.len()
        + edit_resp.output.len()
        + rejected.output.len()) as u64;
    assert_eq!(summary.totals.input_bytes_saved, saved);
    assert_eq!(summary.totals.input_bytes_spent, spent);
    assert_eq!(summary.totals.rejected_edits, 1);
    assert_eq!(summary.totals.edits, 1);
    assert_eq!(summary.totals.peeks, 2);
    assert_eq!(summary.est_input_tokens_saved, (saved - spent) / 4);

    let (human, _) = ws.stats(false, None, false);
    assert!(human.output.contains(" in net, "), "{}", human.output);
    assert!(
        human
            .output
            .contains(&format!("input bytes: {saved} saved, {spent} spent\n")),
        "{}",
        human.output
    );
    assert!(human.output.contains("1 edits, 1 rejected, 0 commits"));
    assert!(human.output.contains("ops: 2p/1f/1e/1r\n"));
}

#[test]
fn full_diff_edit_response_bytes_count_as_spent() {
    let (store, _) = MemFileStore::with_files(&[("big.py", "alpha\nbeta\ngamma\n")]);
    let mut ws = Workspace::new(store);
    let edit_op = checked_replace(1, 2, "beta", "BETA");
    let (resp, _) = ws.exec(&edit_op, "agent-a", "edit", true);
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(
        ws.metrics.summary(None).totals.input_bytes_spent,
        resp.output.len() as u64
    );
}

#[test]
fn exit_code_three_program_failure_is_not_a_rejected_edit() {
    let (store, _) = MemFileStore::with_files(&[("other.py", "alpha\nbeta\n")]);
    let mut ws = Workspace::new(store);

    let (empty, _) = ws.exec("", "agent-a", "empty", false);
    assert_eq!(empty.exit_code, 3);
    let missing_file = checked_replace(1, 1, "alpha", "ALPHA");
    let (resp, events) = ws.exec(&missing_file, "agent-a", "bad", false);
    assert_eq!(resp.exit_code, 3, "{}", resp.output);
    assert!(events.is_empty());

    let summary = ws.metrics.summary(None);
    assert_eq!(summary.totals.rejected_edits, 0);
    assert_eq!(summary.totals.input_bytes_spent, 0);
    assert!(summary.by_actor.is_empty());
}

#[test]
fn stats_supports_by_actor_json_and_reset() {
    let (store, _) =
        MemFileStore::with_files(&[("file.txt", "first long line\nsecond long line\n")]);
    let mut ws = Workspace::new(store);

    let _ = ws.find("first", &[], 10, "agent-a");
    let _ = ws.find("second", &[], 10, "agent-b");

    let (human_resp, human_events) = ws.stats(false, None, false);
    assert_eq!(human_resp.exit_code, 0);
    assert!(human_events.is_empty());
    assert!(human_resp.output.contains("est. bytes/4"));
    assert!(human_resp.output.contains("agent-a"));
    assert!(human_resp.output.contains("agent-b"));

    let (by_a_resp, _) = ws.stats(false, Some("agent-a"), false);
    assert_eq!(by_a_resp.exit_code, 0);
    assert!(by_a_resp.output.contains("1 finds"));
    assert!(!by_a_resp.output.contains("agent-b"));

    let (json_resp, _) = ws.stats(true, Some("agent-a"), false);
    assert_eq!(json_resp.exit_code, 0);
    let parsed: serde_json::Value = serde_json::from_str(&json_resp.output).unwrap();
    assert_eq!(parsed["totals"]["finds"], 1);

    let (reset_resp, reset_events) = ws.stats(false, None, true);
    assert_eq!(reset_resp.exit_code, 0);
    assert_eq!(reset_resp.output, "stats reset\n");
    assert!(matches!(
        reset_events.as_slice(),
        [Event::StatsUpdated { .. }]
    ));
    assert_eq!(ws.metrics.summary(None).totals.finds, 0);
}

#[test]
fn peek_rejects_out_of_bounds_zero_and_inverted_ranges() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "one\ntwo\n")]);
    let mut ws = Workspace::new(store);

    let (zero_start, _) = ws.peek("a.txt", Some(0), Some(1), None, "agent-a");
    assert_eq!(zero_start.exit_code, 3);
    assert!(zero_start.output.contains("1-based"));

    let (zero_end, _) = ws.peek("a.txt", Some(1), Some(0), None, "agent-a");
    assert_eq!(zero_end.exit_code, 3);
    assert!(zero_end.output.contains("1-based"));

    let (oob_resp, _) = ws.peek("a.txt", Some(5), None, None, "agent-a");
    assert_eq!(oob_resp.exit_code, 3);
    assert!(oob_resp.output.contains("out of bounds"));

    let (inv_resp, _) = ws.peek("a.txt", Some(2), Some(1), None, "agent-a");
    assert_eq!(inv_resp.exit_code, 3);
    assert!(inv_resp.output.contains("invalid line range"));
}

#[test]
fn block_replace_conflicts_when_interior_line_changed() {
    let source = "fn compute() {\n    let first = 1;\n    let second = 2;\n}\n";
    let (store, _) = MemFileStore::with_files(&[("lib.rs", source)]);
    let mut ws = Workspace::new(store);

    let agent_b_op = replace_line("lib.rs", 1, 3, "let second = 2;", "    let second = 20;");
    assert_eq!(
        ws.exec(&agent_b_op, "agent-b", "update interior", false)
            .0
            .exit_code,
        0
    );

    let block_replace_op = "replace {\n  file { lib.rs }\n  target { block brace }\n  where { fn compute() }\n  with {\n    fn compute() {\n        let replaced = 0;\n    }\n  }\n}\n";
    let (resp, _) = ws.exec(block_replace_op, "agent-a", "replace block", false);
    assert_eq!(resp.exit_code, 2);
    assert!(resp.output.contains("CONFLICT"));
}

#[test]
fn externally_deleted_dirty_file_returns_stale() {
    let (store, disk) = MemFileStore::with_files(&[("app.txt", "hello\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("app.txt", 1, 1, "hello", "world");
    assert_eq!(ws.exec(&op, "agent-a", "edit", false).0.exit_code, 0);

    disk.lock().unwrap().remove(Path::new("app.txt"));

    let (commit_resp, _) = ws.commit(&["app.txt".into()], "human", true, false);
    assert_eq!(commit_resp.exit_code, 4);
    assert!(commit_resp.output.contains("STALE app.txt"));

    let load_err = ws.ensure_loaded(Path::new("app.txt")).unwrap_err();
    assert_eq!(load_err.0, 4);
    assert!(load_err.1.contains("STALE app.txt"));
}

#[test]
fn diff_by_actor_filters_to_requested_path_and_rejects_invalid_path() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "alpha\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "one", "ONE"),
        replace_line("b.txt", 1, 1, "alpha", "ALPHA"),
    ]);
    assert_eq!(ws.exec(&ops, "agent-a", "edit both", false).0.exit_code, 0);

    let diff_a = ws.diff(Some("a.txt"), None, Some("agent-a"));
    assert_eq!(diff_a.exit_code, 0);
    assert!(diff_a.output.contains("--- a/a.txt"));
    assert!(diff_a.output.contains("+ONE"));
    assert!(!diff_a.output.contains("--- a/b.txt"));
    assert!(!diff_a.output.contains("+ALPHA"));

    let bad_path = ws.diff(Some("../escape.txt"), None, Some("agent-z"));
    assert_eq!(bad_path.exit_code, 3);
}

#[test]
fn same_file_move_and_undo_restores_original_buffer() {
    let (store, _) = MemFileStore::with_files(&[("list.txt", "one\ntwo\nthree\nfour\n")]);
    let mut ws = Workspace::new(store);
    let move_op = "move {\n  file { list.txt@v1 }\n  target { lines 1..1 }\n  first { one }\n  last { one }\n  to {\n    file { list.txt }\n    place { after line }\n    where { three }\n  }\n}\n";
    assert_eq!(ws.exec(move_op, "agent-a", "reorder", false).0.exit_code, 0);
    assert_eq!(
        ws.buffers[Path::new("list.txt")].lines,
        vec!["two", "three", "one", "four"]
    );

    let (undo_resp, _) = ws.undo(None, "agent-a");
    assert_eq!(undo_resp.exit_code, 0);
    assert_eq!(
        ws.buffers[Path::new("list.txt")].lines,
        vec!["one", "two", "three", "four"]
    );
}

#[test]
fn out_of_order_undo_rejected_and_leaves_buffers_untouched() {
    let (store, _) = MemFileStore::with_files(&[("notes.txt", "first\nsecond\n")]);
    let mut ws = Workspace::new(store);
    let op_one = replace_line("notes.txt", 1, 1, "first", "FIRST");
    let op_two = replace_line("notes.txt", 2, 2, "second", "SECOND");
    assert_eq!(ws.exec(&op_one, "agent-a", "tx1", false).0.exit_code, 0);
    assert_eq!(ws.exec(&op_two, "agent-b", "tx2", false).0.exit_code, 0);

    let (undo_resp, _) = ws.undo(Some(1), "human");
    assert_eq!(undo_resp.exit_code, 3);
    assert_eq!(
        ws.buffers[Path::new("notes.txt")].lines,
        vec!["FIRST", "SECOND"]
    );
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
    assert_eq!(ws.tx_log[1].status, TxStatus::Staged);
}

#[test]
fn export_tar_sanitizes_filenames_and_writes_valid_patches() {
    use std::io::Read as _;

    let (store, disk) = MemFileStore::with_files(&[("file.txt", "hello\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("file.txt", 1, 1, "hello", "world");
    assert_eq!(
        ws.exec(&op, "../team/bot", "fix\nheader", false)
            .0
            .exit_code,
        0
    );

    let resp = ws.export_tar("out.tar.gz", None);
    assert_eq!(resp.exit_code, 0);

    let archive_bytes = disk.lock().unwrap()[Path::new("out.tar.gz")].clone();
    let decoder = flate2::read::GzDecoder::new(archive_bytes.as_slice());
    let mut archive = tar::Archive::new(decoder);
    let mut entries = Vec::new();
    for entry_res in archive.entries().unwrap() {
        let mut entry = entry_res.unwrap();
        let path = entry.path().unwrap().display().to_string();
        let mut content = String::new();
        entry.read_to_string(&mut content).unwrap();
        entries.push((path, content));
    }

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0, "0001-tx1-team-bot-fix-header.patch");
    assert!(!entries[0].0.contains(".."));
    assert!(!entries[0].0.contains('/'));
    assert!(
        entries[0]
            .1
            .contains("Subject: [PATCH 0001/1] fix header\n")
    );
    assert!(entries[0].1.contains("+world\n"));
}

/// One alice tx edits `a.txt` and `b.txt`; only `a.txt` is committed.
fn partial_commit_workspace() -> (Workspace<MemFileStore>, MemDisk) {
    let (store, disk) =
        MemFileStore::with_files(&[("a.txt", "a1\n"), ("b.txt", "b1\n"), ("c.txt", "c1\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "a1", "A1\n"),
        replace_line("b.txt", 1, 1, "b1", "B1\n"),
    ]);
    assert_eq!(ws.exec(&ops, "alice", "edit both", false).0.exit_code, 0);
    assert_eq!(
        ws.commit(&["a.txt".into()], "alice", true, false)
            .0
            .exit_code,
        0
    );
    (ws, disk)
}

#[test]
fn export_tar_omits_files_committed_after_partial_commit() {
    use std::io::Read as _;
    let (mut ws, disk) = partial_commit_workspace();
    // A second tx whose only file is clean, but whose status is still Staged.
    let op_c = replace_line("c.txt", 1, 1, "c1", "C1\n");
    assert_eq!(ws.exec(&op_c, "alice", "edit c", false).0.exit_code, 0);
    assert_eq!(
        ws.commit(&["c.txt".into()], "alice", true, false)
            .0
            .exit_code,
        0
    );
    ws.tx_log[1].status = TxStatus::Staged;

    assert_eq!(ws.export_tar("out.tar.gz", None).exit_code, 0);
    let archive_bytes = disk.lock().unwrap()[Path::new("out.tar.gz")].clone();
    let decoder = flate2::read::GzDecoder::new(archive_bytes.as_slice());
    let mut archive = tar::Archive::new(decoder);
    let mut patches = Vec::new();
    for entry_res in archive.entries().unwrap() {
        let mut entry = entry_res.unwrap();
        let mut content = String::new();
        entry.read_to_string(&mut content).unwrap();
        patches.push(content);
    }

    assert_eq!(patches.len(), 1);
    assert!(patches[0].contains("[PATCH 0001/1]"));
    assert!(patches[0].contains("+++ b/b.txt\n"));
    assert!(!patches[0].contains("a.txt"));
    assert!(!patches[0].contains("c.txt"));
}

#[test]
fn diff_by_actor_omits_files_committed_after_partial_commit() {
    let (ws, _) = partial_commit_workspace();

    let all = ws.diff(None, None, Some("alice"));
    assert!(all.output.contains("+++ b/b.txt\n"));
    assert!(!all.output.contains("a.txt"));

    let committed_file = ws.diff(Some("a.txt"), None, Some("alice"));
    assert_eq!(committed_file.output, "");
}

#[test]
fn net_diff_aggregates_modified_files_actors_churn_and_actor_filter() {
    let mut ws = workspace_with_files(&[("a.txt", "l1\nl2\nl3\n"), ("b.txt", "x1\nx2\n")]);

    let empty_resp = ws.net_diff(None, None);
    assert_eq!(empty_resp.exit_code, 0);
    let empty_list: Vec<FileSummary> =
        serde_json::from_value(empty_resp.data.expect("data")).expect("parse");
    assert_eq!(empty_list, Vec::new());

    let op1 = replace_line("a.txt", 1, 2, "l2", "L2_FIRST\n");
    assert_eq!(ws.exec(&op1, "alice", "first edit", false).0.exit_code, 0);
    let op2 = replace_line("a.txt", 2, 2, "L2_FIRST", "L2_SECOND\n");
    assert_eq!(ws.exec(&op2, "bob", "second edit", false).0.exit_code, 0);
    let op3 = replace_line("b.txt", 1, 1, "x1", "X1\n");
    assert_eq!(ws.exec(&op3, "alice", "edit b", false).0.exit_code, 0);

    let resp = ws.net_diff(None, None);
    assert_eq!(resp.exit_code, 0);
    let files: Vec<FileSummary> = serde_json::from_value(resp.data.expect("data")).expect("parse");
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, "a.txt");
    assert_eq!(files[0].added, 1);
    assert_eq!(files[0].removed, 1);
    assert_eq!(files[0].tx_count, 2);
    assert_eq!(files[0].actors, vec!["alice", "bob"]);
    assert_eq!(files[0].churn, 2);
    assert!(
        files[0].diff.contains("-l2\n+L2_SECOND\n"),
        "unexpected diff:\n{}",
        files[0].diff
    );
    assert!(!files[0].diff.contains("L2_FIRST"));

    let bob_resp = ws.net_diff(Some("bob"), None);
    let bob_files: Vec<FileSummary> =
        serde_json::from_value(bob_resp.data.expect("data")).expect("parse");
    assert_eq!(bob_files.len(), 1);
    assert_eq!(bob_files[0].path, "a.txt");
    assert_eq!(bob_files[0].actors, vec!["bob"]);
}

#[test]
fn get_staged_file_returns_lines_with_changed_indices_and_rejects_unstaged() {
    let mut ws = workspace_with_files(&[("a.txt", "one\ntwo\nthree\n")]);

    let missing = ws.get_staged_file("a.txt");
    assert_eq!(missing.exit_code, 3);
    assert!(missing.output.contains("not staged"));

    let escaping = ws.get_staged_file("../outside.txt");
    assert_eq!(escaping.exit_code, 3);

    let (resp, _) = ws.exec(
        &replace_line("a.txt", 1, 2, "two", "TWO\nEXTRA\n"),
        "alice",
        "expand two",
        false,
    );
    assert_eq!(resp.exit_code, 0);

    let staged_resp = ws.get_staged_file("a.txt");
    assert_eq!(staged_resp.exit_code, 0);
    let staged: StagedFile =
        serde_json::from_value(staged_resp.data.expect("data")).expect("parse");
    assert_eq!(staged.path, "a.txt");
    assert_eq!(staged.version, 2);
    assert_eq!(staged.lines, vec!["one", "TWO", "EXTRA", "three"]);
    assert_eq!(staged.changed_lines, vec![2, 3]);
    assert!(staged.trailing_newline);
    assert!(!staged.crlf);
}

struct FailingWriteStore {
    inner: MemFileStore,
    fail_paths: BTreeSet<PathBuf>,
    error_message: String,
}

impl FailingWriteStore {
    fn new(inner: MemFileStore, fail_paths: &[&str], error_message: &str) -> Self {
        let mut paths = BTreeSet::new();
        for path in fail_paths {
            paths.insert(PathBuf::from(path));
        }
        Self {
            inner,
            fail_paths: paths,
            error_message: error_message.to_string(),
        }
    }
}

impl FileStore for FailingWriteStore {
    fn root_display(&self) -> String {
        self.inner.root_display()
    }

    fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
        self.inner.resolve_rel_path(raw)
    }

    fn exists(&self, rel: &Path) -> bool {
        self.inner.exists(rel)
    }

    fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
        self.inner.read_bytes(rel)
    }

    fn read_bytes_capped(
        &self,
        rel: &Path,
        max_bytes: usize,
        nul_sniff_bytes: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        self.inner
            .read_bytes_capped(rel, max_bytes, nul_sniff_bytes)
    }

    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
        if self.fail_paths.contains(rel) {
            return Err(self.error_message.clone());
        }
        self.inner.write_atomic(rel, bytes)
    }

    fn list_files(&self, search_roots: &[PathBuf]) -> Vec<PathBuf> {
        self.inner.list_files(search_roots)
    }
}

#[test]
fn partial_commit_failure_records_written_files_and_emits_events() {
    let (inner, disk) = MemFileStore::with_files(&[("a.txt", "old a\n"), ("b.txt", "old b\n")]);
    let store = FailingWriteStore::new(inner, &["b.txt"], "disk full");
    let mut workspace = Workspace::new(store);

    let _ = workspace.peek("a.txt", Some(1), Some(1), None, "agent-a");
    let _ = workspace.peek("b.txt", Some(1), Some(1), None, "agent-b");

    let op_a = replace_line("a.txt", 1, 1, "old a", "new a\n");
    let op_b = replace_line("b.txt", 1, 1, "old b", "new b\n");
    assert_eq!(
        workspace
            .exec(&op_a, "agent-a", "edit a", false)
            .0
            .exit_code,
        0
    );
    assert_eq!(
        workspace
            .exec(&op_b, "agent-b", "edit b", false)
            .0
            .exit_code,
        0
    );

    let (resp, events) = workspace.commit(&["a.txt".into(), "b.txt".into()], "human", true, false);
    assert_eq!(resp.exit_code, 3);
    assert!(resp.output.contains("disk full"), "output: {}", resp.output);

    let disk_guard = disk.lock().unwrap();
    assert_eq!(disk_guard.get(Path::new("a.txt")).unwrap(), b"new a\n");
    assert_eq!(disk_guard.get(Path::new("b.txt")).unwrap(), b"old b\n");
    drop(disk_guard);

    assert_eq!(workspace.tx_log[0].status, TxStatus::Committed);
    assert_eq!(workspace.tx_log[1].status, TxStatus::Staged);

    let summary = workspace.metrics.summary(None);
    assert_eq!(summary.totals.commits, 1);
    assert!(summary.totals.files_modified.contains("a.txt"));

    let committed_event = events.iter().find_map(|event| match event {
        Event::Committed {
            files,
            tx_ids,
            actor,
        } => Some((files, tx_ids, actor)),
        _ => None,
    });
    assert_eq!(
        committed_event,
        Some((
            &vec!["a.txt".to_string()],
            &vec![1u64],
            &"human".to_string()
        ))
    );
}

#[test]
fn first_file_commit_failure_records_no_commit_and_emits_no_events() {
    let (inner, disk) = MemFileStore::with_files(&[("a.txt", "old a\n"), ("b.txt", "old b\n")]);
    let store = FailingWriteStore::new(inner, &["a.txt"], "disk full");
    let mut workspace = Workspace::new(store);

    let _ = workspace.peek("a.txt", Some(1), Some(1), None, "agent-a");
    let _ = workspace.peek("b.txt", Some(1), Some(1), None, "agent-b");

    let op_a = replace_line("a.txt", 1, 1, "old a", "new a\n");
    let op_b = replace_line("b.txt", 1, 1, "old b", "new b\n");
    assert_eq!(
        workspace
            .exec(&op_a, "agent-a", "edit a", false)
            .0
            .exit_code,
        0
    );
    assert_eq!(
        workspace
            .exec(&op_b, "agent-b", "edit b", false)
            .0
            .exit_code,
        0
    );

    let (resp, events) = workspace.commit(&["a.txt".into(), "b.txt".into()], "human", true, false);
    assert_eq!(resp.exit_code, 3);
    assert!(resp.output.contains("disk full"), "output: {}", resp.output);
    assert!(events.is_empty());

    let disk_guard = disk.lock().unwrap();
    assert_eq!(disk_guard.get(Path::new("a.txt")).unwrap(), b"old a\n");
    assert_eq!(disk_guard.get(Path::new("b.txt")).unwrap(), b"old b\n");
    drop(disk_guard);

    assert_eq!(workspace.tx_log[0].status, TxStatus::Staged);
    assert_eq!(workspace.tx_log[1].status, TxStatus::Staged);
    assert_eq!(workspace.metrics.summary(None).totals.commits, 0);
}

#[test]
fn find_refreshes_clean_cached_buffer_after_external_disk_edit() {
    let (store, disk) = MemFileStore::with_files(&[("notes.txt", "old_token\n")]);
    let mut ws = Workspace::new(store);

    let (peek_resp, _) = ws.peek("notes.txt", Some(1), Some(1), None, "agent-a");
    assert_eq!(peek_resp.exit_code, 0);

    disk.lock()
        .unwrap()
        .insert(PathBuf::from("notes.txt"), b"new_token\n".to_vec());

    let (new_resp, _) = ws.find("new_token", &[], 20, "agent-a");
    assert_eq!(new_resp.output, "notes.txt@v1\n1:new_token\n");

    let (old_resp, _) = ws.find("old_token", &[], 20, "agent-a");
    assert_eq!(old_resp.output, "0 matches\n");
}

#[test]
fn find_skips_oversized_and_binary_files() {
    let mut oversized = vec![b'a'; 8 * 1024 * 1024];
    oversized.extend_from_slice(b"\nneedle\n");
    let binary = b"prefix\0needle\n".to_vec();

    let (store, disk) = MemFileStore::with_files(&[("small.txt", "needle\n")]);
    {
        let mut guard = disk.lock().unwrap();
        guard.insert(PathBuf::from("huge.txt"), oversized);
        guard.insert(PathBuf::from("blob.bin"), binary);
    }
    let mut ws = Workspace::new(store);

    let (resp, _) = ws.find("needle", &[], 20, "agent-a");
    assert_eq!(resp.output, "small.txt@v1\n1:needle\n");
}

#[test]
fn commit_explicit_clean_or_unloaded_paths_is_noop() {
    let (store, _disk) = MemFileStore::with_files(&[("clean.txt", "hello\n")]);
    let mut workspace = Workspace::new(store);

    let (peek_resp, _) = workspace.peek("clean.txt", Some(1), Some(1), None, "agent-a");
    assert_eq!(peek_resp.exit_code, 0);

    let (clean_resp, clean_events) = workspace.commit(&["clean.txt".into()], "human", true, false);
    assert_eq!(clean_resp.exit_code, 0);
    assert_eq!(clean_resp.output, "nothing to commit\n");
    assert!(clean_events.is_empty());
    assert_eq!(workspace.metrics.summary(None).totals.commits, 0);

    let (missing_resp, missing_events) =
        workspace.commit(&["missing.txt".into()], "human", true, false);
    assert_eq!(missing_resp.exit_code, 0);
    assert_eq!(missing_resp.output, "nothing to commit\n");
    assert!(missing_events.is_empty());
    assert_eq!(workspace.metrics.summary(None).totals.commits, 0);

    let (json_resp, json_events) = workspace.commit(&["clean.txt".into()], "human", true, true);
    assert_eq!(json_resp.exit_code, 0);
    assert!(json_events.is_empty());
    let parsed: serde_json::Value = serde_json::from_str(&json_resp.output).unwrap();
    assert_eq!(parsed["committed"], false);
    assert_eq!(workspace.metrics.summary(None).totals.commits, 0);
}

#[test]
fn diff_filter_keeps_deleted_lines_starting_with_dash_dash_a() {
    let (store, _) = MemFileStore::with_files(&[
        ("query.sql", "-- a/comment\nSELECT 1;\n"),
        ("other.sql", "SELECT 9;\n"),
    ]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_lines(
            "query.sql",
            1,
            1,
            2,
            "-- a/comment",
            "SELECT 1;",
            "SELECT 2;",
        ),
        replace_line("other.sql", 1, 1, "SELECT 9;", "SELECT 10;"),
    ]);
    assert_eq!(ws.exec(&ops, "agent-a", "edit sql", false).0.exit_code, 0);

    let diff_query = ws.diff(Some("query.sql"), None, Some("agent-a"));
    assert_eq!(diff_query.exit_code, 0);
    assert!(
        diff_query.output.contains("--- a/comment"),
        "missing deleted comment line in:\n{}",
        diff_query.output
    );
    assert!(
        diff_query.output.contains("+SELECT 2;"),
        "missing replacement line in:\n{}",
        diff_query.output
    );
    assert!(!diff_query.output.contains("other.sql"));
    assert!(!diff_query.output.contains("+SELECT 10;"));
}

#[test]
fn diff_filter_ignores_deleted_header_lookalike_in_other_file() {
    let (store, _) = MemFileStore::with_files(&[
        ("other.sql", "-- a/query.sql\nSELECT 9;\n"),
        ("query.sql", "SELECT 1;\n"),
    ]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_lines(
            "other.sql",
            1,
            1,
            2,
            "-- a/query.sql",
            "SELECT 9;",
            "SELECT 10;",
        ),
        replace_line("query.sql", 1, 1, "SELECT 1;", "SELECT 2;"),
    ]);
    assert_eq!(ws.exec(&ops, "agent-a", "edit sql", false).0.exit_code, 0);

    let diff_query = ws.diff(Some("query.sql"), None, Some("agent-a"));
    assert_eq!(diff_query.exit_code, 0);
    assert!(
        diff_query
            .output
            .contains("--- a/query.sql\n+++ b/query.sql\n")
    );
    assert!(diff_query.output.contains("+SELECT 2;"));
    assert!(!diff_query.output.contains("other.sql"));
    assert!(!diff_query.output.contains("+SELECT 10;"));
}

#[test]
fn state_seq_tracks_emitted_events_and_snapshot_view_filters_by_actor() {
    let (store, _) = MemFileStore::with_files(&[("demo.txt", "alpha\nbeta\ngamma\n")]);
    let mut ws = Workspace::new(store);
    assert_eq!(ws.state_seq(), 0);

    let (peek_resp, peek_events) = ws.peek("demo.txt", Some(1), Some(3), None, "alice");
    assert_eq!(peek_resp.exit_code, 0);
    assert_eq!(ws.state_seq(), peek_events.len() as u64);

    let edit_op = replace_line("demo.txt", 1, 2, "beta", "BETA\n");
    let (edit_resp, edit_events) = ws.exec(&edit_op, "alice", "upper beta", false);
    assert_eq!(edit_resp.exit_code, 0);
    let expected_seq = (peek_events.len() + edit_events.len()) as u64;
    assert_eq!(ws.state_seq(), expected_seq);

    // Trigger a conflict from bob against the edited line.
    let conflict_op = replace_line("demo.txt", 1, 2, "beta", "OTHER\n");
    let (conflict_resp, conflict_events) = ws.exec(&conflict_op, "bob", "conflicting edit", false);
    assert_eq!(conflict_resp.exit_code, 2);
    let expected_seq = expected_seq + conflict_events.len() as u64;
    assert_eq!(ws.state_seq(), expected_seq);

    let full_view = ws.snapshot_view(10, None);
    assert_eq!(full_view.state_seq, expected_seq);
    assert_eq!(full_view.txs.len(), 1);
    assert_eq!(full_view.files.len(), 1);
    assert_eq!(full_view.files[0].path, "demo.txt");
    assert_eq!(
        full_view
            .last_focus
            .as_ref()
            .map(|focus| focus.actor.as_str()),
        Some("alice")
    );
    assert_eq!(full_view.recent_conflicts.len(), 1);
    assert_eq!(full_view.recent_conflicts[0].actor, "bob");
    assert!(full_view.client_state.is_none());

    let alice_view = ws.snapshot_view(10, Some("alice"));
    assert_eq!(alice_view.txs.len(), 1);
    assert_eq!(alice_view.files.len(), 1);
    assert!(alice_view.last_focus.is_some());
    assert_eq!(alice_view.recent_conflicts.len(), 0);

    let bob_view = ws.snapshot_view(10, Some("bob"));
    assert_eq!(bob_view.txs.len(), 0);
    assert_eq!(bob_view.files.len(), 0);
    assert!(bob_view.last_focus.is_none());
    assert_eq!(bob_view.recent_conflicts.len(), 1);

    // Snapshot and restore preserve state_seq, last_focus, and recent_conflicts.
    let saved = ws.snapshot();
    let (restore_store, _) = MemFileStore::with_files(&[("demo.txt", "alpha\nbeta\ngamma\n")]);
    let mut restored = Workspace::new(restore_store);
    restored.restore_snapshot(saved);
    let restored_view = restored.snapshot_view(10, None);
    assert_eq!(restored_view.state_seq, expected_seq);
    assert_eq!(restored_view.last_focus, full_view.last_focus);
    assert_eq!(restored_view.recent_conflicts, full_view.recent_conflicts);
}

#[test]
fn recent_conflicts_are_bounded_to_cap() {
    let (store, _) = MemFileStore::with_files(&[("demo.txt", "alpha\nbeta\n")]);
    let mut ws = Workspace::new(store);
    let first_op = replace_line("demo.txt", 1, 1, "alpha", "ALPHA\n");
    assert_eq!(ws.exec(&first_op, "alice", "init", false).0.exit_code, 0);

    for attempt in 0..(MAX_RECENT_CONFLICTS + 5) {
        let bad_op = replace_line("demo.txt", 1, 1, "alpha", &format!("CONFLICT_{attempt}\n"));
        let (resp, _) = ws.exec(&bad_op, &format!("bot-{attempt}"), "race", false);
        assert_eq!(resp.exit_code, 2);
    }

    let view = ws.snapshot_view(10, None);
    assert_eq!(view.recent_conflicts.len(), MAX_RECENT_CONFLICTS);
    assert_eq!(view.recent_conflicts[0].actor, "bot-5");
    assert_eq!(
        view.recent_conflicts[MAX_RECENT_CONFLICTS - 1].actor,
        format!("bot-{}", MAX_RECENT_CONFLICTS + 4)
    );
}

#[test]
fn get_tx_file_diff_reconstructs_staged_and_committed_txs() {
    let mut ws = workspace_with_files(&[("demo.rs", "line 1\nline 2\nline 3\n")]);
    let op = replace_line("demo.rs", 1, 2, "line 2", "line 2 edited\nline 2 extra");
    let (edit_resp, _) = ws.exec(&op, "alice", "edit line 2", false);
    assert_eq!(edit_resp.exit_code, 0);

    // Staged transaction diff.
    let staged_resp = ws.get_tx_file_diff(1, "demo.rs");
    assert_eq!(staged_resp.exit_code, 0);
    let staged_diff: TxFileDiff =
        serde_json::from_value(staged_resp.data.expect("staged diff payload")).expect("decode");
    assert_eq!(staged_diff.tx_id, 1);
    assert_eq!(staged_diff.path, "demo.rs");
    assert_eq!(staged_diff.before_lines, vec!["line 1", "line 2", "line 3"]);
    assert_eq!(
        staged_diff.after_lines,
        vec!["line 1", "line 2 edited", "line 2 extra", "line 3"]
    );

    // Commit so disk == RAM, then verify diff still reconstructs before/after.
    let (commit_resp, _) = ws.commit(&[], "human", true, false);
    assert_eq!(commit_resp.exit_code, 0);
    let committed_resp = ws.get_tx_file_diff(1, "demo.rs");
    assert_eq!(committed_resp.exit_code, 0);
    let committed_diff: TxFileDiff =
        serde_json::from_value(committed_resp.data.expect("committed diff payload"))
            .expect("decode");
    assert_eq!(committed_diff, staged_diff);

    // Rejects when buffer is no longer cached in RAM (unverified disk content).
    ws.buffers.remove(Path::new("demo.rs"));
    let reloaded_resp = ws.get_tx_file_diff(1, "demo.rs");
    assert_eq!(reloaded_resp.exit_code, 3);
    assert!(reloaded_resp.output.contains("no longer available"));
}

fn decode_tx_diff(resp: Response) -> TxFileDiff {
    assert_eq!(resp.exit_code, 0, "unexpected error: {}", resp.output);
    serde_json::from_value(resp.data.expect("tx diff payload")).expect("decode tx diff")
}

#[test]
fn get_tx_file_diff_reconstructs_earlier_tx_across_later_edits() {
    let mut ws = workspace_with_files(&[("notes.txt", "alpha\nbeta\ngamma\ndelta\n")]);
    let tx1_op = insert_at(
        "notes.txt",
        "after line }\n  where { alpha",
        "inserted_1\ninserted_2",
    );
    let tx2_op = replace_lines("notes.txt", 2, 5, 6, "gamma", "delta", "GAMMA_DELTA");
    let tx3_op = delete_lines("notes.txt", 3, 1, 1, "alpha", "alpha");
    assert_eq!(ws.exec(&tx1_op, "alice", "tx1", false).0.exit_code, 0);
    assert_eq!(ws.exec(&tx2_op, "bob", "tx2", false).0.exit_code, 0);
    assert_eq!(ws.exec(&tx3_op, "carol", "tx3", false).0.exit_code, 0);
    // Revert tx3 so a reverted later tx is skipped during reverse-splice walk.
    assert_eq!(ws.undo(Some(3), "human").0.exit_code, 0);

    let after_tx1 = [
        "alpha",
        "inserted_1",
        "inserted_2",
        "beta",
        "gamma",
        "delta",
    ];
    let diff1 = decode_tx_diff(ws.get_tx_file_diff(1, "notes.txt"));
    assert_eq!(diff1.before_lines, ["alpha", "beta", "gamma", "delta"]);
    assert_eq!(diff1.after_lines, after_tx1);

    let diff2 = decode_tx_diff(ws.get_tx_file_diff(2, "notes.txt"));
    assert_eq!(diff2.before_lines, after_tx1);
    assert_eq!(
        diff2.after_lines,
        ["alpha", "inserted_1", "inserted_2", "beta", "GAMMA_DELTA"]
    );
}

#[test]
fn get_tx_file_diff_rejects_unknown_reverted_and_unmodified_files() {
    let mut ws = workspace_with_files(&[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let op = replace_line("a.txt", 1, 1, "one", "ONE");
    assert_eq!(ws.exec(&op, "alice", "edit a", false).0.exit_code, 0);

    let missing = ws.get_tx_file_diff(99, "a.txt");
    assert_eq!(missing.exit_code, 3);
    assert!(missing.output.contains("not found"));

    let wrong_file = ws.get_tx_file_diff(1, "b.txt");
    assert_eq!(wrong_file.exit_code, 3);
    assert!(wrong_file.output.contains("did not modify"));

    assert_eq!(ws.undo(Some(1), "human").0.exit_code, 0);
    let reverted = ws.get_tx_file_diff(1, "a.txt");
    assert_eq!(reverted.exit_code, 3);
    assert!(reverted.output.contains("reverted"));
}

#[test]
fn net_diff_by_actor_isolates_diff_counts_and_churn_on_shared_file() {
    let content = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
    let mut ws = workspace_with_files(&[("a.txt", content)]);

    let op1 = replace_line("a.txt", 1, 1, "l1", "L1_ALICE\n");
    assert_eq!(ws.exec(&op1, "alice", "edit line 1", false).0.exit_code, 0);
    let op2 = replace_line("a.txt", 2, 10, "l10", "L10_BOB\n");
    assert_eq!(ws.exec(&op2, "bob", "edit line 10", false).0.exit_code, 0);

    let bob_resp = ws.net_diff(Some("bob"), None);
    assert_eq!(bob_resp.exit_code, 0);
    let bob_files: Vec<FileSummary> =
        serde_json::from_value(bob_resp.data.expect("data")).expect("parse");
    assert_eq!(bob_files.len(), 1);
    assert_eq!(bob_files[0].added, 1);
    assert_eq!(bob_files[0].removed, 1);
    assert_eq!(bob_files[0].tx_count, 1);
    assert_eq!(bob_files[0].actors, vec!["bob"]);
    assert_eq!(bob_files[0].churn, 0);
    assert!(bob_files[0].diff.contains("+L10_BOB"));
    assert!(!bob_files[0].diff.contains("L1_ALICE"));
}

#[test]
fn net_diff_excludes_already_committed_tx_after_partial_multi_file_commit() {
    let mut ws = workspace_with_files(&[("a.txt", "a1\na2\n"), ("b.txt", "b1\nb2\n")]);

    let op_a = replace_line("a.txt", 1, 1, "a1", "A1_ALICE\n");
    let op_b = replace_line("b.txt", 1, 1, "b1", "B1_ALICE\n");
    assert_eq!(
        ws.exec(&program(&[op_a, op_b]), "alice", "edit both", false)
            .0
            .exit_code,
        0
    );

    let (commit_resp, _) = ws.commit(&["a.txt".into()], "alice", true, false);
    assert_eq!(commit_resp.exit_code, 0);

    let op_a2 = replace_line("a.txt", 2, 2, "a2", "A2_BOB\n");
    assert_eq!(
        ws.exec(&op_a2, "bob", "edit a after commit", false)
            .0
            .exit_code,
        0
    );

    let all_resp = ws.net_diff(None, None);
    assert_eq!(all_resp.exit_code, 0);
    let all_files: Vec<FileSummary> =
        serde_json::from_value(all_resp.data.expect("data")).expect("parse");
    let a_summary = all_files
        .iter()
        .find(|item| item.path == "a.txt")
        .expect("a.txt present");
    assert_eq!(a_summary.tx_count, 1);
    assert_eq!(a_summary.actors, vec!["bob"]);
    assert_eq!(a_summary.churn, 0);

    let alice_resp = ws.net_diff(Some("alice"), None);
    let alice_files: Vec<FileSummary> =
        serde_json::from_value(alice_resp.data.expect("data")).expect("parse");
    assert_eq!(alice_files.len(), 1);
    assert_eq!(alice_files[0].path, "b.txt");
}

#[test]
fn snapshot_view_filters_stats_by_actor() {
    let (store, _) = MemFileStore::with_files(&[("demo.txt", "alpha\nbeta\ngamma\n")]);
    let mut ws = Workspace::new(store);

    assert_eq!(
        ws.peek("demo.txt", Some(1), Some(3), None, "alice")
            .0
            .exit_code,
        0
    );
    let edit_op = replace_line("demo.txt", 1, 2, "beta", "BETA\n");
    assert_eq!(
        ws.exec(&edit_op, "alice", "upper beta", false).0.exit_code,
        0
    );
    let conflict_op = replace_line("demo.txt", 1, 2, "beta", "OTHER\n");
    assert_eq!(
        ws.exec(&conflict_op, "bob", "conflict", false).0.exit_code,
        2
    );

    let bob_view = ws.snapshot_view(10, Some("bob"));
    assert_eq!(bob_view.stats.totals.peeks, 0);
    assert_eq!(bob_view.stats.totals.edits, 0);
    assert_eq!(bob_view.stats.totals.rejected_edits, 1);
    assert!(!bob_view.stats.by_actor.contains_key("alice"));
}

#[test]
fn get_staged_file_rejects_clean_peeked_and_committed_buffers() {
    let mut ws = workspace_with_files(&[("a.txt", "one\ntwo\n")]);

    assert_eq!(
        ws.peek("a.txt", Some(1), Some(2), None, "alice")
            .0
            .exit_code,
        0
    );
    let peeked = ws.get_staged_file("a.txt");
    assert_eq!(peeked.exit_code, 3);
    assert!(peeked.output.contains("not staged"));

    let op = replace_line("a.txt", 1, 1, "one", "ONE\n");
    assert_eq!(ws.exec(&op, "alice", "edit a", false).0.exit_code, 0);
    assert_eq!(ws.commit(&[], "alice", true, false).0.exit_code, 0);

    let committed = ws.get_staged_file("a.txt");
    assert_eq!(committed.exit_code, 3);
    assert!(committed.output.contains("not staged"));
}

#[test]
fn get_tx_file_diff_rejects_after_external_disk_overwrite_and_reload() {
    let (store, files) = MemFileStore::with_files(&[("demo.rs", "line 1\nline 2\nline 3\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("demo.rs", 1, 2, "line 2", "line 2 edited\n");
    assert_eq!(ws.exec(&op, "alice", "edit", false).0.exit_code, 0);
    assert_eq!(ws.commit(&[], "human", true, false).0.exit_code, 0);

    // External overwrite followed by peek replaces buffer and clears history.
    files.lock().unwrap().insert(
        PathBuf::from("demo.rs"),
        b"completely\ndifferent\n".to_vec(),
    );
    assert_eq!(
        ws.peek("demo.rs", Some(1), Some(2), None, "alice")
            .0
            .exit_code,
        0
    );
    let after_peek = ws.get_tx_file_diff(1, "demo.rs");
    assert_eq!(after_peek.exit_code, 3);
    assert!(after_peek.output.contains("no longer available"));

    // Partial commit followed by reload also clears history for the reloaded file.
    let mut ws2 = workspace_with_files(&[("a.txt", "a1\n"), ("b.txt", "b1\n")]);
    let op_a = replace_line("a.txt", 1, 1, "a1", "A1\n");
    let op_b = replace_line("b.txt", 1, 1, "b1", "B1\n");
    assert_eq!(ws2.exec(&op_a, "alice", "edit a", false).0.exit_code, 0);
    assert_eq!(ws2.exec(&op_b, "alice", "edit b", false).0.exit_code, 0);
    assert_eq!(
        ws2.commit(&["a.txt".into()], "alice", true, false)
            .0
            .exit_code,
        0
    );
    assert_eq!(ws2.reload(&["a.txt".into()]).0.exit_code, 0);
    let after_reload = ws2.get_tx_file_diff(1, "a.txt");
    assert_eq!(after_reload.exit_code, 3);
    assert!(after_reload.output.contains("no longer available"));
}

#[test]
fn net_diff_by_actor_counts_lines_starting_with_diff_header_prefixes() {
    let mut ws = workspace_with_files(&[("query.sql", "-- a/comment\nSELECT 1;\nkeep\ntail\n")]);
    let alice_op = replace_lines(
        "query.sql",
        1,
        1,
        2,
        "-- a/comment",
        "SELECT 1;",
        "++ b/replacement",
    );
    assert_eq!(
        ws.exec(&alice_op, "alice", "replace header-like lines", false)
            .0
            .exit_code,
        0
    );
    let bob_op = replace_line("query.sql", 2, 3, "tail", "TAIL\n");
    assert_eq!(ws.exec(&bob_op, "bob", "edit tail", false).0.exit_code, 0);

    let alice_resp = ws.net_diff(Some("alice"), None);
    assert_eq!(alice_resp.exit_code, 0);
    let summaries: Vec<FileSummary> =
        serde_json::from_value(alice_resp.data.expect("data")).expect("parse");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].added, 1);
    assert_eq!(summaries[0].removed, 2);
    assert_eq!(summaries[0].churn, 0);
}

#[test]
fn net_diff_by_actor_nets_repeated_edits_and_rebases_hunk_lines_on_shared_file() {
    let content = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
    let mut ws = workspace_with_files(&[("shared.txt", content)]);

    let op1 = replace_line("shared.txt", 1, 1, "l1", "A_TEMP\n");
    assert_eq!(ws.exec(&op1, "alice", "temp edit", false).0.exit_code, 0);
    let op2 = replace_line("shared.txt", 2, 1, "A_TEMP", "A_FINAL\n");
    assert_eq!(ws.exec(&op2, "alice", "final edit", false).0.exit_code, 0);
    let op3 = replace_line("shared.txt", 3, 10, "l10", "B_FINAL\n");
    assert_eq!(ws.exec(&op3, "bob", "bob edit", false).0.exit_code, 0);

    let alice_resp = ws.net_diff(Some("alice"), None);
    assert_eq!(alice_resp.exit_code, 0);
    let summaries: Vec<FileSummary> =
        serde_json::from_value(alice_resp.data.expect("data")).expect("parse");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].added, 1);
    assert_eq!(summaries[0].removed, 1);
    assert_eq!(summaries[0].churn, 2);
    assert!(summaries[0].diff.contains("+A_FINAL"));
    assert!(!summaries[0].diff.contains("A_TEMP"));
    assert!(!summaries[0].diff.contains("B_FINAL"));
}

#[test]
fn net_diff_by_actor_reports_current_line_numbers_after_other_actor_inserts_above() {
    let content = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
    let mut ws = workspace_with_files(&[("shifted.txt", content)]);

    let alice_op = replace_line("shifted.txt", 1, 10, "l10", "L10_ALICE\n");
    assert_eq!(
        ws.exec(&alice_op, "alice", "edit line 10", false)
            .0
            .exit_code,
        0
    );
    let bob_op = insert_at("shifted.txt", "before first line", "b1\nb2\nb3\nb4\nb5");
    assert_eq!(
        ws.exec(&bob_op, "bob", "insert 5 lines above", false)
            .0
            .exit_code,
        0
    );

    let alice_resp = ws.net_diff(Some("alice"), None);
    assert_eq!(alice_resp.exit_code, 0);
    let summaries: Vec<FileSummary> =
        serde_json::from_value(alice_resp.data.expect("data")).expect("parse");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].added, 1);
    assert_eq!(summaries[0].removed, 1);
    assert_eq!(summaries[0].churn, 0);
    assert!(summaries[0].diff.contains("+L10_ALICE"));
    assert!(!summaries[0].diff.contains("+b1"));
    assert!(
        summaries[0].diff.contains("@@ -12,4 +12,4 @@"),
        "expected shifted hunk header in diff:\n{}",
        summaries[0].diff
    );
}

#[test]
fn mixed_line_endings_are_refused_without_mutating_state() {
    let mixed = b"a\r\nb\nc\n".to_vec();
    let (store, disk) = MemFileStore::with_files(&[("m.txt", "x\n"), ("clean.txt", "x\n")]);
    let mut ws = Workspace::new(store);

    let (loaded, _) = ws.peek("clean.txt", None, None, None, "agent-a");
    assert_eq!(loaded.exit_code, 0);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("clean.txt"), mixed.clone());
    let (stale, _) = ws.peek("clean.txt", None, None, None, "agent-a");
    assert_eq!(stale.exit_code, 3);
    assert!(
        stale.output.contains("mixed line endings"),
        "{:?}",
        stale.output
    );

    disk.lock().unwrap().insert(PathBuf::from("m.txt"), mixed);
    let (fresh, _) = ws.peek("m.txt", None, None, None, "agent-a");
    assert_eq!(fresh.exit_code, 3);
    let (reload, events) = ws.reload(&["m.txt".into()]);
    assert_eq!(reload.exit_code, 3);
    assert!(
        reload.output.contains("mixed line endings"),
        "{:?}",
        reload.output
    );
    assert!(events.is_empty());
    assert!(!ws.buffers.contains_key(Path::new("m.txt")));
}

#[test]
fn undo_refuses_when_one_tx_file_was_committed() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "a", "A"),
        replace_line("b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&ops, "agent", "both", false).0.exit_code, 0);
    assert_eq!(
        ws.commit(&["a.txt".into()], "human", true, false)
            .0
            .exit_code,
        0
    );
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);

    let (resp, events) = ws.undo(None, "agent");
    assert_eq!(resp.exit_code, 3);
    assert!(
        resp.output.contains("a.txt is already on disk"),
        "{}",
        resp.output
    );
    assert!(events.is_empty());
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["A"]);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["B"]);
    assert_eq!(
        disk.lock().unwrap().get(Path::new("a.txt")).unwrap(),
        b"A\n"
    );
}

#[test]
fn undo_reverts_multi_file_tx_when_nothing_was_committed() {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "a", "A"),
        replace_line("b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&ops, "agent", "both", false).0.exit_code, 0);

    let (resp, _) = ws.undo(None, "agent");
    assert_eq!(resp.exit_code, 0);
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["a"]);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["b"]);
}

#[test]
fn commit_temp_file_failure_writes_no_file() {
    use crate::store::OsFileStore;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    let root = std::env::temp_dir().join(format!("tx-commit-no-write-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("sub")).expect("create dirs");
    fs::write(root.join("a.txt"), b"a\n").expect("write a");
    fs::write(root.join("sub/b.txt"), b"b\n").expect("write b");
    let mut ws = Workspace::new(OsFileStore::new(&root).expect("init store"));
    let ops = program(&[
        replace_line("a.txt", 1, 1, "a", "A"),
        replace_line("sub/b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&ops, "agent", "both", false).0.exit_code, 0);

    fs::set_permissions(root.join("sub"), fs::Permissions::from_mode(0o555)).expect("lock dir");
    let locked = fs::write(root.join("sub/probe"), b"x").is_err();
    let (resp, _) = ws.commit(&["a.txt".into(), "sub/b.txt".into()], "human", true, false);
    fs::set_permissions(root.join("sub"), fs::Permissions::from_mode(0o755)).expect("unlock dir");
    let on_disk = fs::read(root.join("a.txt")).expect("read a");
    let _ = fs::remove_dir_all(&root);

    if !locked {
        return; // root ignores the mode, so the failure cannot happen
    }
    assert_eq!(resp.exit_code, 3);
    assert!(resp.output.contains("sub/b.txt"), "{}", resp.output);
    assert_eq!(on_disk, b"a\n");
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
}

#[test]
fn partial_commit_error_lists_written_files() {
    let (inner, _) = MemFileStore::with_files(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let store = FailingWriteStore::new(inner, &["b.txt"], "disk full");
    let mut ws = Workspace::new(store);
    let ops = program(&[
        replace_line("a.txt", 1, 1, "a", "A"),
        replace_line("b.txt", 1, 1, "b", "B"),
    ]);
    assert_eq!(ws.exec(&ops, "agent", "both", false).0.exit_code, 0);

    let (resp, _) = ws.commit(&["a.txt".into(), "b.txt".into()], "human", true, false);
    assert_eq!(resp.exit_code, 3);
    assert!(resp.output.contains("disk full"), "{}", resp.output);
    assert!(
        resp.output.contains("already written: a.txt"),
        "{}",
        resp.output
    );
}

#[test]
fn commit_prunes_history_and_old_version_conflicts() {
    let (store, _disk) = MemFileStore::with_files(&[("a.txt", "x0\nl2\nl3\n")]);
    let mut ws = Workspace::new(store);
    for round in 1..=300 {
        let version = ws
            .buffers
            .get(Path::new("a.txt"))
            .map_or(1, |buf| buf.version);
        let op = replace_line(
            "a.txt",
            version,
            1,
            &format!("x{}", round - 1),
            &format!("x{round}"),
        );
        assert_eq!(ws.exec(&op, "agent", "edit", false).0.exit_code, 0);
    }
    assert_eq!(ws.commit(&[], "human", true, false).0.exit_code, 0);
    assert!(ws.buffers[Path::new("a.txt")].history.len() <= 256);

    let stale = replace_line("a.txt", 1, 2, "l2", "L2");
    let (resp, _) = ws.exec(&stale, "agent", "stale", false);
    assert_ne!(resp.exit_code, 0);
    assert!(resp.output.contains("pruned"), "{}", resp.output);
}

#[test]
fn commit_keeps_only_newest_finished_transactions() {
    let (store, _disk) = MemFileStore::with_files(&[("a.txt", "x0\n")]);
    let mut ws = Workspace::new(store);
    for round in 1..=1100 {
        let version = ws
            .buffers
            .get(Path::new("a.txt"))
            .map_or(1, |buf| buf.version);
        let op = replace_line(
            "a.txt",
            version,
            1,
            &format!("x{}", round - 1),
            &format!("x{round}"),
        );
        assert_eq!(ws.exec(&op, "agent", "edit", false).0.exit_code, 0);
        assert_eq!(ws.commit(&[], "human", true, false).0.exit_code, 0);
    }
    assert_eq!(ws.tx_log.len(), 1000);
    assert_eq!(ws.tx_log.first().map(|tx| tx.id), Some(101));
    assert_eq!(ws.tx_log.last().map(|tx| tx.id), Some(1100));
}

#[cfg(unix)]
fn symlink_commit_setup(tag: &str) -> (PathBuf, Workspace<crate::store::OsFileStore>) {
    use std::fs;
    let base = std::env::temp_dir().join(format!("tx-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("root/sub")).expect("create root");
    fs::create_dir_all(base.join("outside")).expect("create outside");
    fs::write(base.join("root/sub/f.txt"), b"x\n").expect("write inner");
    fs::write(base.join("outside/f.txt"), b"x\n").expect("write outside");
    let store = crate::store::OsFileStore::new(&base.join("root")).expect("init store");
    let mut ws = Workspace::new(store);
    let ops = replace_line("sub/f.txt", 1, 1, "x", "y");
    assert_eq!(ws.exec(&ops, "agent", "edit", false).0.exit_code, 0);
    (base, ws)
}

#[test]
#[cfg(unix)]
fn commit_refuses_target_redirected_outside_root_by_symlink() {
    use std::fs;
    let (base, mut ws) = symlink_commit_setup("commit-symlink-escape");
    fs::rename(base.join("root/sub"), base.join("root/sub.bak")).expect("move dir");
    std::os::unix::fs::symlink(base.join("outside"), base.join("root/sub")).expect("link");

    let (resp, _) = ws.commit(&[], "human", true, false);
    let outside = fs::read(base.join("outside/f.txt")).expect("read outside");
    let _ = fs::remove_dir_all(&base);

    assert_eq!(resp.exit_code, 3, "{}", resp.output);
    assert!(resp.output.contains("nothing written"), "{}", resp.output);
    assert_eq!(outside, b"x\n");
    assert_eq!(ws.tx_log[0].status, TxStatus::Staged);
}

#[test]
#[cfg(unix)]
fn commit_without_symlink_swap_still_writes() {
    use std::fs;
    let (base, mut ws) = symlink_commit_setup("commit-symlink-ok");

    let (resp, _) = ws.commit(&[], "human", true, false);
    let inner = fs::read(base.join("root/sub/f.txt")).expect("read inner");
    let _ = fs::remove_dir_all(&base);

    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(inner, b"y\n");
}

fn two_actor_workspace() -> Workspace<MemFileStore> {
    let (store, _) = MemFileStore::with_files(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let mut ws = Workspace::new(store);
    let alice = replace_line("a.txt", 1, 1, "a", "A");
    let bob = replace_line("b.txt", 1, 1, "b", "B");
    assert_eq!(ws.exec(&alice, "alice", "a", false).0.exit_code, 0);
    assert_eq!(ws.exec(&bob, "bob", "b", false).0.exit_code, 0);
    ws
}

#[test]
fn bare_undo_refuses_latest_tx_of_another_actor() {
    let mut ws = two_actor_workspace();
    let (resp, events) = ws.undo(None, "alice");
    assert_eq!(resp.exit_code, 3);
    let want = "latest staged tx#2 is by bob; pass its id to undo it";
    assert!(resp.output.contains(want), "{}", resp.output);
    assert!(events.is_empty());
    assert_eq!(ws.tx_log[1].status, TxStatus::Staged);
    assert_eq!(ws.buffers[Path::new("b.txt")].lines, vec!["B"]);
}

#[test]
fn bare_undo_reverts_latest_tx_of_the_same_actor() {
    let mut ws = two_actor_workspace();
    let (resp, _) = ws.undo(None, "bob");
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(ws.tx_log[1].status, TxStatus::Reverted);
}

#[test]
fn undo_with_id_reverts_tx_of_another_actor() {
    let mut ws = two_actor_workspace();
    let (resp, _) = ws.undo(Some(2), "alice");
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(ws.tx_log[1].status, TxStatus::Reverted);
}

#[test]
fn tx_file_diff_names_pruning_for_old_committed_tx() {
    let (store, _disk) = MemFileStore::with_files(&[("a.txt", "x0\n")]);
    let mut ws = Workspace::new(store);
    for round in 1..=Buffer::HISTORY_KEEP + 5 {
        let version = ws
            .buffers
            .get(Path::new("a.txt"))
            .map_or(1, |buf| buf.version);
        let (old, new) = (format!("x{}", round - 1), format!("x{round}"));
        let op = replace_line("a.txt", version, 1, &old, &new);
        assert_eq!(ws.exec(&op, "agent", "edit", false).0.exit_code, 0);
    }
    assert_eq!(ws.commit(&[], "human", true, false).0.exit_code, 0);

    let resp = ws.get_tx_file_diff(1, "a.txt");
    assert_eq!(resp.exit_code, 3);
    assert!(
        resp.output.contains("pruned after commit"),
        "{}",
        resp.output
    );
    assert!(!resp.output.contains("after reload"), "{}", resp.output);
}

#[test]
fn tx_file_diff_still_names_reload_when_nothing_was_pruned() {
    let (store, _disk) = MemFileStore::with_files(&[("a.txt", "a\n")]);
    let mut ws = Workspace::new(store);
    let op = replace_line("a.txt", 1, 1, "a", "A");
    assert_eq!(ws.exec(&op, "agent", "edit", false).0.exit_code, 0);
    assert_eq!(ws.commit(&[], "human", true, false).0.exit_code, 0);
    assert_eq!(ws.reload(&["a.txt".into()]).0.exit_code, 0);

    let resp = ws.get_tx_file_diff(1, "a.txt");
    assert_eq!(resp.exit_code, 3);
    assert!(resp.output.contains("after reload"), "{}", resp.output);
    assert!(!resp.output.contains("pruned"), "{}", resp.output);
}

#[test]
fn staging_an_edit_shares_the_base_lines_of_the_old_buffer() {
    let mut ws = workspace_with_files(&[("a.txt", "one\ntwo\n")]);
    let _ = ws.peek("a.txt", Some(1), Some(2), None, "agent");
    let base = Arc::clone(&ws.buffers[Path::new("a.txt")].base_lines);
    let (resp, _) = ws.exec(
        &replace_line("a.txt", 1, 1, "one", "ONE"),
        "agent",
        "edit",
        false,
    );
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert!(Arc::ptr_eq(
        &base,
        &ws.buffers[Path::new("a.txt")].base_lines
    ));
}

#[test]
fn ensure_loaded_skips_the_disk_read_while_the_fingerprint_holds() {
    let (mut store, disk) = MemFileStore::with_files(&[("a.txt", "one\n")]);
    store.fingerprint = Some("same");
    let mut ws = Workspace::new(store);
    let _ = ws.peek("a.txt", Some(1), Some(1), None, "agent");
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("a.txt"), b"two\n".to_vec());
    let _ = ws.peek("a.txt", Some(1), Some(1), None, "agent");
    assert_eq!(ws.buffers[Path::new("a.txt")].lines, vec!["one"]);
}

#[test]
fn silent_reload_rejects_an_edit_from_before_the_reload() {
    let (store, disk) = MemFileStore::with_files(&[("f.txt", "item 1\nitem 2\n")]);
    let mut ws = Workspace::new(store);
    assert_eq!(
        ws.peek("f.txt", Some(1), Some(2), None, "agent")
            .0
            .exit_code,
        0
    );
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("f.txt"), b"item 0\nitem 1\nitem 2\n".to_vec());

    let op = replace_line("f.txt", 1, 2, "item", "item X");
    let (resp, _) = ws.exec(&op, "agent", "stale edit", false);
    assert_ne!(resp.exit_code, 0, "{}", resp.output);
    assert!(resp.output.contains("v1"), "{}", resp.output);
    assert_eq!(
        ws.buffers[Path::new("f.txt")].lines,
        ["item 0", "item 1", "item 2"]
    );
}

#[test]
fn explicit_reload_rejects_an_edit_from_before_the_reload() {
    let (store, disk) = MemFileStore::with_files(&[("f.txt", "item 1\nitem 2\n")]);
    let mut ws = Workspace::new(store);
    assert_eq!(
        ws.peek("f.txt", Some(1), Some(2), None, "agent")
            .0
            .exit_code,
        0
    );
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("f.txt"), b"item 0\nitem 1\nitem 2\n".to_vec());
    assert_eq!(ws.reload(&["f.txt".into()]).0.exit_code, 0);

    let op = replace_line("f.txt", 1, 2, "item", "item X");
    let (resp, _) = ws.exec(&op, "agent", "stale edit", false);
    assert_ne!(resp.exit_code, 0, "{}", resp.output);
    assert!(
        resp.output.contains("reloaded from disk"),
        "{}",
        resp.output
    );
    assert_eq!(
        ws.buffers[Path::new("f.txt")].lines,
        ["item 0", "item 1", "item 2"]
    );
}

#[test]
fn commit_finishes_transactions_that_cancel_each_other_out() {
    let mut ws = workspace_with_files(&[("a.txt", "a\n")]);
    let up = replace_line("a.txt", 1, 1, "a", "A");
    assert_eq!(ws.exec(&up, "agent", "up", false).0.exit_code, 0);
    let down = replace_line("a.txt", 2, 1, "A", "a");
    assert_eq!(ws.exec(&down, "agent", "down", false).0.exit_code, 0);

    let (resp, events) = ws.commit(&[], "human", true, false);
    assert!(resp.output.contains("nothing to commit"), "{}", resp.output);
    assert_eq!(ws.tx_log[0].status, TxStatus::Committed);
    assert_eq!(ws.tx_log[1].status, TxStatus::Committed);
    assert!(matches!(
        events.first(),
        Some(Event::Committed { files, tx_ids, .. }) if files.is_empty() && tx_ids == &[1, 2]
    ));
    let (undo, _) = ws.undo(Some(1), "agent");
    assert_ne!(undo.exit_code, 0, "{}", undo.output);
}

#[test]
fn commit_by_path_finishes_transactions_that_cancel_each_other_out() {
    let mut ws = workspace_with_files(&[("a.txt", "a\n")]);
    let up = replace_line("a.txt", 1, 1, "a", "A");
    assert_eq!(ws.exec(&up, "agent", "up", false).0.exit_code, 0);
    let down = replace_line("a.txt", 2, 1, "A", "a");
    assert_eq!(ws.exec(&down, "agent", "down", false).0.exit_code, 0);

    let (resp, _) = ws.commit(&["a.txt".into()], "human", true, false);
    assert!(resp.output.contains("nothing to commit"), "{}", resp.output);
    assert!(ws.tx_log.iter().all(|tx| tx.status == TxStatus::Committed));
}

/// Resolves `link` to a.txt once, then to b.txt: a symlink retargeted mid-program.
struct RetargetStore {
    inner: MemFileStore,
    calls: std::sync::atomic::AtomicUsize,
}

impl FileStore for RetargetStore {
    fn root_display(&self) -> String {
        self.inner.root_display()
    }

    fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
        if raw != "link" {
            return self.inner.resolve_rel_path(raw);
        }
        let seen = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(PathBuf::from(if seen == 0 { "a.txt" } else { "b.txt" }))
    }

    fn exists(&self, rel: &Path) -> bool {
        self.inner.exists(rel)
    }

    fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
        self.inner.read_bytes(rel)
    }

    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
        self.inner.write_atomic(rel, bytes)
    }

    fn list_files(&self, search_roots: &[PathBuf]) -> Vec<PathBuf> {
        self.inner.list_files(search_roots)
    }
}

fn retargeting_workspace() -> Workspace<RetargetStore> {
    let (inner, _) = MemFileStore::with_files(&[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    Workspace::new(RetargetStore { inner, calls })
}

#[test]
fn a_retargeted_path_never_stages_on_the_file_it_resolves_to_later() {
    let mut ws = retargeting_workspace();
    let op = replace_line("link", 1, 1, "one", "ONE");
    let (resp, _) = ws.exec(&op, "agent", "edit", false);
    assert_eq!(resp.exit_code, 3, "{}", resp.output);
    assert!(resp.output.contains("cannot be loaded"), "{}", resp.output);
    assert!(ws.tx_log.is_empty());
    assert!(!ws.buffers.contains_key(Path::new("b.txt")));
}

/// alice stages line 1 of `a.txt`; bob stages line 2 of `a.txt` and `b.txt`.
fn shared_file_workspace() -> (Workspace<MemFileStore>, MemDisk) {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "a1\na2\n"), ("b.txt", "b1\n")]);
    let mut ws = Workspace::new(store);
    let alice = replace_line("a.txt", 1, 1, "a1", "A1\n");
    assert_eq!(ws.exec(&alice, "alice", "a1", false).0.exit_code, 0);
    let bob = program(&[
        replace_line("a.txt", 1, 2, "a2", "A2\n"),
        replace_line("b.txt", 1, 1, "b1", "B1\n"),
    ]);
    assert_eq!(ws.exec(&bob, "bob", "a2 b1", false).0.exit_code, 0);
    (ws, disk)
}

#[test]
fn commit_refuses_a_file_that_holds_another_actors_staged_edits() {
    let (mut ws, disk) = shared_file_workspace();
    let (resp, events) = ws.commit(&["a.txt".into()], "bob", false, false);
    assert_eq!(resp.exit_code, 3, "{}", resp.output);
    assert!(
        resp.output
            .contains("a.txt has staged edits from tx#1 by alice"),
        "{}",
        resp.output
    );
    assert!(resp.output.contains("tx commit --all"), "{}", resp.output);
    assert!(events.is_empty());
    assert_eq!(disk.lock().unwrap()[Path::new("a.txt")], b"a1\na2\n");
    assert!(ws.tx_log.iter().all(|tx| tx.status == TxStatus::Staged));
}

#[test]
fn commit_all_writes_every_actors_staged_edits() {
    let (mut ws, disk) = shared_file_workspace();
    let (resp, _) = ws.commit(&["a.txt".into()], "bob", true, false);
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(disk.lock().unwrap()[Path::new("a.txt")], b"A1\nA2\n");
}

#[test]
fn bare_commit_takes_only_the_files_the_actor_staged() {
    let (store, disk) = MemFileStore::with_files(&[("a.txt", "a1\n"), ("b.txt", "b1\n")]);
    let mut ws = Workspace::new(store);
    let alice = replace_line("a.txt", 1, 1, "a1", "A1\n");
    assert_eq!(ws.exec(&alice, "alice", "a", false).0.exit_code, 0);
    let bob = replace_line("b.txt", 1, 1, "b1", "B1\n");
    assert_eq!(ws.exec(&bob, "bob", "b", false).0.exit_code, 0);

    let (resp, _) = ws.commit(&[], "alice", false, false);
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    {
        let written = disk.lock().unwrap();
        assert_eq!(written[Path::new("a.txt")], b"A1\n");
        assert_eq!(written[Path::new("b.txt")], b"b1\n");
    }
    assert_eq!(ws.tx_log[0].status, TxStatus::Committed);
    assert_eq!(ws.tx_log[1].status, TxStatus::Staged);
}
