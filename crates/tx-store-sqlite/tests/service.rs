//! `tx_app::handle` runs one request against a real store: load, apply,
//! save, commit. These checks run it against SQLite and a temp workspace.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use tx_app::{
    EventsAfter, Handled, LogDetail, MAX_CLIENT_SESSIONS, OsFileStore, PersistDelta, Store,
    WorkspaceSnapshot, handle,
};
use tx_domain::protocol::{Event, Request, Response};
use tx_store_sqlite::SqliteStore;

const ACTOR: &str = "bot-a";
const ORIGINAL: &str = "alpha\nbeta\ngamma\n";
const EDITED: &str = "alpha\nBETA\ngamma\n";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempRoot {
    dir: PathBuf,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tx-service-{label}-{}-{seq}", std::process::id()));
        fs::create_dir_all(dir.join("src")).expect("create temp root");
        fs::write(dir.join("src/a.txt"), ORIGINAL).expect("write fixture");
        Self { dir }
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.dir.join("state.db")).expect("open sqlite store")
    }

    fn run(&self, req: Request) -> Response {
        self.run_on(&mut self.store(), req)
            .expect("handle request")
            .response
    }

    fn run_on<S: Store>(&self, store: &mut S, req: Request) -> Result<Handled, String> {
        let files = OsFileStore::new(&self.dir).expect("open file store");
        handle(files, store, req)
    }

    fn disk(&self) -> String {
        fs::read_to_string(self.dir.join("src/a.txt")).expect("read fixture")
    }

    fn snapshot(&self) -> WorkspaceSnapshot {
        self.store()
            .load_snapshot(LogDetail::Full)
            .expect("load snapshot")
            .expect("snapshot exists")
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn exec_upper_beta() -> Request {
    Request::Exec {
        program: "sub {\n  file { src/a.txt }\n  target { all lines }\n  find { beta }\n  with { BETA }\n  expect { 1 }\n}\n"
            .into(),
        actor: ACTOR.into(),
        intent: "upper beta".into(),
        diff: false,
    }
}

fn commit_all() -> Request {
    Request::Commit {
        paths: Vec::new(),
        actor: ACTOR.into(),
        json: false,
        all: true,
    }
}

fn staged_root(label: &str) -> TempRoot {
    let root = TempRoot::new(label);
    let resp = root.run(exec_upper_beta());
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    root
}

fn assert_real_diff(text: &str) {
    assert!(
        text.contains("-beta") && text.contains("+BETA"),
        "expected the staged diff, got: {text:?}"
    );
}

#[test]
fn log_returns_the_diff_of_each_transaction() {
    let root = staged_root("full-log");
    let resp = root.run(Request::Log {
        limit: 5,
        json: true,
        by: None,
    });
    let data = resp.data.expect("log payload");
    assert_real_diff(data[0]["diff"].as_str().expect("diff text"));
}

#[test]
fn diff_of_one_transaction_returns_its_diff() {
    let root = staged_root("full-diff");
    let resp = root.run(Request::Diff {
        path: None,
        tx_id: Some(1),
        by: None,
    });
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_real_diff(&resp.output);
}

#[test]
fn net_diff_by_actor_counts_the_lines_of_that_actor() {
    let root = staged_root("full-net-diff");
    let other = Request::Exec {
        program: "sub {\n  file { src/a.txt }\n  target { all lines }\n  find { gamma }\n  with { GAMMA }\n  expect { 1 }\n}\n"
            .into(),
        actor: "bot-b".into(),
        intent: "upper gamma".into(),
        diff: false,
    };
    assert_eq!(root.run(other).exit_code, 0);
    let resp = root.run(Request::NetDiff {
        by: Some(ACTOR.into()),
        path: None,
    });
    let data = resp.data.expect("net diff payload");
    assert_eq!(data[0]["added"], 1, "got: {data}");
    assert_eq!(data[0]["removed"], 1, "got: {data}");
    let diff = data[0]["diff"].as_str().expect("diff text");
    assert_real_diff(diff);
    assert!(!diff.contains("+GAMMA"), "the diff of bot-b leaked: {diff}");
}

#[test]
fn undo_restores_the_staged_text() {
    let root = staged_root("full-undo");
    let resp = root.run(Request::Undo {
        tx_id: None,
        actor: ACTOR.into(),
    });
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    let status = root.run(Request::Status { json: true });
    let dirty = &status.data.expect("status payload")["dirty_files"];
    assert_eq!(dirty, &serde_json::json!({}), "undo left staged text");
    for buf in root.snapshot().buffers {
        assert_eq!(buf.lines, ["alpha", "beta", "gamma"]);
    }
}

#[test]
fn tx_file_diff_returns_the_diff_of_the_file() {
    let root = staged_root("full-tx-file-diff");
    let resp = root.run(Request::GetTxFileDiff {
        tx_id: 1,
        path: "src/a.txt".into(),
    });
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    let data = resp.data.expect("tx file diff payload");
    assert_eq!(data["before_lines"][1], "beta", "got: {data}");
    assert_eq!(data["after_lines"][1], "BETA", "got: {data}");
}

#[test]
fn watch_snapshot_carries_the_diff_of_each_transaction() {
    let root = staged_root("full-snapshot");
    let resp = root.run(Request::Snapshot {
        session: None,
        limit: 5,
        by: None,
    });
    let data = resp.data.expect("snapshot payload");
    assert_real_diff(data["txs"][0]["diff"].as_str().expect("diff text"));
}

#[test]
fn reload_of_a_deleted_file_deletes_its_buffer_from_the_store() {
    let root = staged_root("reload-deleted");
    assert_eq!(root.snapshot().buffers.len(), 1);
    fs::remove_file(root.dir.join("src/a.txt")).expect("delete fixture");

    let resp = root.run(Request::Reload {
        paths: vec!["src/a.txt".into()],
    });
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    let buffers = root.snapshot().buffers;
    assert!(buffers.is_empty(), "stale buffer stayed: {buffers:?}");
}

#[test]
fn reload_of_a_file_on_disk_keeps_no_row_for_the_clean_buffer() {
    let root = staged_root("reload-present");
    let resp = root.run(Request::Reload {
        paths: vec!["src/a.txt".into()],
    });
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert!(root.snapshot().buffers.is_empty());
}

#[test]
fn each_event_is_stored_with_the_next_sequence_number() {
    let root = TempRoot::new("events");
    let peek = Request::Peek {
        path: "src/a.txt".into(),
        start: Some(1),
        end: Some(2),
        block: None,
        actor: ACTOR.into(),
    };
    let first = root.run_on(&mut root.store(), peek.clone()).expect("peek");
    let second = root.run_on(&mut root.store(), peek).expect("peek");
    let seqs: Vec<u64> = first
        .events
        .iter()
        .chain(&second.events)
        .map(|(seq, _)| *seq)
        .collect();
    assert_eq!(seqs, [1, 2]);
    let EventsAfter::Events(stored) = Store::events_after(&root.store(), 0).expect("events") else {
        panic!("unexpected gap");
    };
    assert_eq!(stored.len(), 2);
    assert!(matches!(stored[1], (2, Event::Focus { .. })));
}

/// A store that fails at commit, as a process killed between the source
/// file writes and the SQLite commit.
struct CrashAtCommit(SqliteStore);

impl Store for CrashAtCommit {
    fn begin(&mut self) -> Result<(), String> {
        self.0.begin()
    }
    fn commit(&mut self) -> Result<(), String> {
        Err("killed before the store commit".into())
    }
    fn rollback(&mut self) -> Result<(), String> {
        self.0.rollback()
    }
    fn load_snapshot(&self, log: LogDetail) -> Result<Option<WorkspaceSnapshot>, String> {
        Store::load_snapshot(&self.0, log)
    }
    fn load_snapshot_of(
        &self,
        log: LogDetail,
        paths: &[PathBuf],
    ) -> Result<Option<WorkspaceSnapshot>, String> {
        Store::load_snapshot_of(&self.0, log, paths)
    }
    fn load_client_sessions(&self) -> Result<Vec<(String, serde_json::Value)>, String> {
        Store::load_client_sessions(&self.0)
    }
    fn apply(&mut self, delta: &PersistDelta) -> Result<(), String> {
        self.0.apply(delta)
    }
    fn append_events(&mut self, events: &[(u64, Event)]) -> Result<(), String> {
        Store::append_events(&mut self.0, events)
    }
    fn events_after(&self, seq: u64) -> Result<EventsAfter, String> {
        Store::events_after(&self.0, seq)
    }
}

#[test]
fn commit_writes_source_files_before_the_store_commits() {
    let root = staged_root("crash-order");
    let err = root
        .run_on(&mut CrashAtCommit(root.store()), commit_all())
        .expect_err("the store commit fails");
    assert!(err.contains("killed"), "got: {err}");
    assert_eq!(root.disk(), EDITED, "source files reach disk first");
    assert_eq!(
        root.snapshot().buffers.len(),
        1,
        "the store kept the staged row"
    );
}

#[test]
fn a_command_after_a_crash_at_commit_does_not_write_old_text_again() {
    let root = staged_root("crash-recover");
    let _ = root.run_on(&mut CrashAtCommit(root.store()), commit_all());
    // Another writer changes the file after the crash.
    fs::write(root.dir.join("src/a.txt"), "outside\n").expect("outside write");

    let status = root.run(Request::Status { json: false });
    assert_eq!(status.exit_code, 0, "{}", status.output);
    let again = root.run(commit_all());
    assert_eq!(again.exit_code, 4, "{}", again.output);
    assert!(again.output.contains("STALE"), "{}", again.output);
    assert_eq!(
        root.disk(),
        "outside\n",
        "the staged text must not reach disk again"
    );
}

#[test]
fn a_failed_request_rolls_back_every_store_write() {
    let root = TempRoot::new("rollback");
    let peek = Request::Peek {
        path: "src/a.txt".into(),
        start: Some(1),
        end: Some(1),
        block: None,
        actor: ACTOR.into(),
    };
    let _ = root.run_on(&mut CrashAtCommit(root.store()), peek);
    let EventsAfter::Events(stored) = Store::events_after(&root.store(), 0).expect("events") else {
        panic!("unexpected gap");
    };
    assert!(
        stored.is_empty(),
        "a rolled-back request left events: {stored:?}"
    );
}

#[test]
fn put_client_state_keeps_the_newest_sessions() {
    let root = TempRoot::new("sessions");
    let put = |session: &str| {
        let resp = root.run(Request::PutClientState {
            session: session.into(),
            state: serde_json::json!({}),
        });
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
    };
    for index in 0..=MAX_CLIENT_SESSIONS {
        put(&format!("sess-{index:03}"));
    }
    // Touching the oldest survivor keeps it, so the next session evicts sess-002.
    put("sess-001");
    put("sess-new");
    let stored: Vec<String> = root
        .store()
        .load_client_sessions()
        .expect("load sessions")
        .into_iter()
        .map(|(session, _)| session)
        .collect();
    assert_eq!(stored.len(), MAX_CLIENT_SESSIONS);
    for gone in ["sess-000", "sess-002"] {
        assert!(!stored.iter().any(|id| id == gone), "{gone} kept");
    }
    for kept in ["sess-001", "sess-new"] {
        assert!(stored.iter().any(|id| id == kept), "{kept} evicted");
    }
}

fn peek_all(actor: &str) -> Request {
    Request::Peek {
        path: "src/a.txt".into(),
        start: Some(1),
        end: Some(3),
        block: None,
        actor: actor.into(),
    }
}

fn replace_line(actor: &str, find: &str, with: &str) -> Request {
    Request::Exec {
        program: format!(
            "replace {{\n  file {{ src/a.txt }}\n  target {{ line }}\n  where {{ {find} }}\n  with {{ {with} }}\n}}\n"
        ),
        actor: actor.into(),
        intent: format!("{find} to {with}"),
        diff: false,
    }
}

#[test]
fn a_read_in_one_process_vouches_for_a_text_edit_in_the_next() {
    let root = TempRoot::new("reads-persist");
    assert_eq!(root.run(peek_all(ACTOR)).exit_code, 0);
    let other = root.run(replace_line("bot-b", "beta", "BETA"));
    assert_eq!(other.exit_code, 0, "{}", other.output);
    assert_eq!(root.run(peek_all(ACTOR)).exit_code, 0);

    let resp = root.run(replace_line(ACTOR, "BETA", "Beta"));
    assert_eq!(
        resp.exit_code, 0,
        "the read of bot-a was lost: {}",
        resp.output
    );
}

#[test]
fn a_text_edit_without_a_new_read_still_conflicts() {
    let root = TempRoot::new("reads-stale");
    assert_eq!(root.run(peek_all(ACTOR)).exit_code, 0);
    let other = root.run(replace_line("bot-b", "beta", "BETA"));
    assert_eq!(other.exit_code, 0, "{}", other.output);

    let resp = root.run(replace_line(ACTOR, "BETA", "Beta"));
    assert_eq!(resp.exit_code, 2, "{}", resp.output);
}
