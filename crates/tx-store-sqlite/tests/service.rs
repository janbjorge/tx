//! `tx_app::handle` runs one request against a real store: load, apply,
//! save, commit. These checks run it against SQLite and a temp workspace.

use rusqlite::Connection;
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tx_app::{
    FileStore, Handled, LogDetail, MAX_CLIENT_SESSIONS, OsFileStore, PersistDelta, Store,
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
        program: "sub\n  file\n    | src/a.txt\n  target\n    | all lines\n  find\n    | beta\n  with\n    | BETA\n  expect\n    | 1\nend\n"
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
        path: None,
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
        program: "sub\n  file\n    | src/a.txt\n  target\n    | all lines\n  find\n    | gamma\n  with\n    | GAMMA\n  expect\n    | 1\nend\n"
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
fn reload_of_a_file_on_disk_keeps_the_row_of_the_new_version() {
    let root = staged_root("reload-present");
    let resp = root.run(Request::Reload {
        paths: vec!["src/a.txt".into()],
    });
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    let buffers = root.snapshot().buffers;
    assert_eq!(buffers.len(), 1);
    assert!(buffers[0].version > 1);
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
    let Some(stored) = root.store().stamped_events_after(0).expect("events") else {
        panic!("unexpected gap");
    };
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[1].seq, 2);
    assert!(matches!(stored[1].event, Event::Focus { .. }));
}

/// A refused request has no state change to record, so it leaves an
/// `Action` event that watch can show.
#[test]
fn a_failed_request_leaves_an_action_event() {
    let root = TempRoot::new("failed");
    let bad_exec = Request::Exec {
        program: "garbage\n".into(),
        actor: ACTOR.into(),
        intent: "bad".into(),
        diff: false,
    };
    let bad_peek = Request::Peek {
        path: "src/missing.txt".into(),
        start: Some(1),
        end: Some(2),
        block: None,
        actor: ACTOR.into(),
    };
    let bad_undo = Request::Undo {
        tx_id: Some(99),
        actor: ACTOR.into(),
    };
    // Another actor's staged edit in the file refuses this commit.
    assert_eq!(root.run(exec_upper_beta()).exit_code, 0);
    let bad_commit = Request::Commit {
        paths: vec!["src/a.txt".into()],
        actor: "bot-b".into(),
        json: false,
        all: false,
    };
    for (req, who, expected) in [
        (bad_exec, ACTOR, "exec"),
        (bad_peek, ACTOR, "peek"),
        (bad_undo, ACTOR, "undo"),
        (bad_commit, "bot-b", "commit"),
    ] {
        let handled = root.run_on(&mut root.store(), req).expect("handle");
        assert_ne!(handled.response.exit_code, 0, "{expected}");
        let [
            (
                _,
                Event::Action {
                    actor,
                    verb,
                    exit_code,
                    ..
                },
            ),
        ] = &handled.events[..]
        else {
            panic!("{expected}: want one Action, got {:?}", handled.events);
        };
        assert_eq!((actor.as_str(), verb.as_str()), (who, expected));
        assert_eq!(*exit_code, handled.response.exit_code);
    }
}

/// A store that fails at commit, as a process killed between the source
/// file writes and the SQLite commit.
struct CrashAtCommit(SqliteStore);

impl Store for CrashAtCommit {
    fn begin(&mut self) -> Result<(), String> {
        self.0.begin()
    }
    fn begin_read(&mut self) -> Result<(), String> {
        self.0.begin_read()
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
    fn dirty_candidates(&self) -> Result<(Vec<PathBuf>, usize), String> {
        Store::dirty_candidates(&self.0)
    }
    fn state_seq(&self) -> Result<u64, String> {
        Store::state_seq(&self.0)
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
    let Some(stored) = root.store().stamped_events_after(0).expect("events") else {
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
            "replace\n  file\n    | src/a.txt\n  target\n    | line\n  where\n    | {find}\n  with\n    | {with}\nend\n"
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
    assert_eq!(resp.exit_code, 4, "{}", resp.output);
}

fn commit_by(actor: &str) -> Request {
    Request::Commit {
        paths: Vec::new(),
        actor: actor.into(),
        json: false,
        all: true,
    }
}

#[test]
fn a_first_read_of_a_clean_file_still_guards_a_text_edit() {
    let root = TempRoot::new("reads-first");
    assert_eq!(root.run(peek_all(ACTOR)).exit_code, 0);
    let other = root.run(replace_line("bot-b", "beta", "BETA"));
    assert_eq!(other.exit_code, 0, "{}", other.output);
    assert_eq!(root.run(commit_by("bot-b")).exit_code, 0);

    let resp = root.run(replace_line(ACTOR, "BETA", "Beta"));
    assert_eq!(resp.exit_code, 4, "{}", resp.output);
    assert_eq!(root.disk(), EDITED);
}

#[test]
fn a_first_read_of_an_unchanged_file_lets_a_text_edit_through() {
    let root = TempRoot::new("reads-first-same");
    assert_eq!(root.run(peek_all(ACTOR)).exit_code, 0);
    let resp = root.run(replace_line(ACTOR, "beta", "Beta"));
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
}

fn version_of(output: &str) -> u64 {
    let after = output.split("@v").nth(1).expect("a path@vN header");
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().expect("a version number")
}

fn insert_after_line_three_at(version: u64) -> Request {
    Request::Exec {
        program: format!(
            "insert\n  file\n    | src/a.txt@v{version}\n  place\n    | after lines 3..3\n  with\n    | INSERTED\nend\n"
        ),
        actor: ACTOR.into(),
        intent: "insert at a version".into(),
        diff: false,
    }
}

fn replace_span_at(version: u64) -> Request {
    Request::Exec {
        program: format!(
            "replace\n  file\n    | src/a.txt@v{version}\n  target\n    | lines 2..2\n  first\n    | BETA\n  last\n    | BETA\n  with\n    | Beta\nend\n"
        ),
        actor: ACTOR.into(),
        intent: "span at a version".into(),
        diff: false,
    }
}

#[test]
fn a_file_read_before_a_disk_change_refuses_a_line_place_at_that_version() {
    let root = TempRoot::new("read-then-disk");
    let read = root.run(peek_all(ACTOR));
    assert_eq!(read.exit_code, 0, "{}", read.output);
    let version = version_of(&read.output);
    fs::write(
        root.dir.join("src/a.txt"),
        "new1\nnew2\nalpha\nbeta\ngamma\n",
    )
    .expect("change disk");

    let resp = root.run(insert_after_line_three_at(version));
    assert_eq!(resp.exit_code, 4, "{}", resp.output);
    assert!(root.snapshot().tx_log.is_empty(), "the edit was staged");
}

#[test]
fn a_file_read_and_not_changed_accepts_a_line_place_at_that_version() {
    let root = TempRoot::new("read-then-same");
    let version = version_of(&root.run(peek_all(ACTOR)).output);

    let resp = root.run(insert_after_line_three_at(version));
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
}

#[test]
fn a_file_reloaded_after_a_disk_change_keeps_its_version() {
    let root = staged_root("reload-version");
    assert_eq!(root.run(commit_all()).exit_code, 0);
    let old = version_of(&root.run(peek_all(ACTOR)).output);
    fs::write(root.dir.join("src/a.txt"), "alpha\nBETA\ngamma\ndelta\n").expect("change disk");

    let first = version_of(&root.run(peek_all(ACTOR)).output);
    assert!(first > old, "reload gave v{first}, was v{old}");
    let second = version_of(&root.run(peek_all(ACTOR)).output);
    assert_eq!(second, first);

    let stale = root.run(replace_span_at(old));
    assert_eq!(stale.exit_code, 4, "{}", stale.output);
    let fresh = root.run(replace_span_at(first));
    assert_eq!(fresh.exit_code, 0, "{}", fresh.output);
}

#[test]
fn a_find_saves_its_read_without_a_rerun() {
    let root = TempRoot::new("find-saves");
    let mut store = Recording::new(root.store());
    let found = root
        .run_on(&mut store, find_for(ACTOR, "beta"))
        .expect("find")
        .response;
    assert_eq!(found.exit_code, 0, "{}", found.output);
    let other = root.run(replace_line("bot-b", "beta", "BETA"));
    assert_eq!(other.exit_code, 0, "{}", other.output);
    assert_eq!(root.run(commit_by("bot-b")).exit_code, 0);

    let resp = root.run(replace_line(ACTOR, "BETA", "Beta"));
    assert_eq!(resp.exit_code, 4, "{}", resp.output);
    assert_eq!(store.begins, ["begin_read", "begin"]);
}

/// The save of a probe needs only the event counter. It must not parse
/// the transaction log again under the write lock.
#[test]
fn saving_a_probe_loads_no_second_snapshot() {
    let root = TempRoot::new("find-counter");
    let mut store = Recording::new(root.store());
    let found = root
        .run_on(&mut store, find_for(ACTOR, "beta"))
        .expect("find")
        .response;
    assert_eq!(found.exit_code, 0, "{}", found.output);
    assert_eq!(store.begins, ["begin_read", "begin"]);
    assert_eq!(store.snapshot_loads.get(), 1, "the save loaded the log");
}

/// Records the transaction kind that each request opens, the snapshot
/// loads, and whether the request saved anything.
struct Recording {
    inner: SqliteStore,
    begins: Vec<&'static str>,
    snapshot_loads: Cell<usize>,
    full_loads: Cell<usize>,
    loaded: RefCell<Vec<PathBuf>>,
    wrote: bool,
    /// Runs once, just before the first write transaction opens.
    before_begin: Option<Box<dyn FnOnce()>>,
}

impl Recording {
    fn new(inner: SqliteStore) -> Self {
        Self {
            inner,
            begins: Vec::new(),
            snapshot_loads: Cell::new(0),
            full_loads: Cell::new(0),
            loaded: RefCell::new(Vec::new()),
            wrote: false,
            before_begin: None,
        }
    }
}

impl Store for Recording {
    fn begin(&mut self) -> Result<(), String> {
        if let Some(hook) = self.before_begin.take() {
            hook();
        }
        self.begins.push("begin");
        self.inner.begin()
    }
    fn begin_read(&mut self) -> Result<(), String> {
        self.begins.push("begin_read");
        self.inner.begin_read()
    }
    fn commit(&mut self) -> Result<(), String> {
        self.inner.commit()
    }
    fn rollback(&mut self) -> Result<(), String> {
        self.inner.rollback()
    }
    fn load_snapshot(&self, log: LogDetail) -> Result<Option<WorkspaceSnapshot>, String> {
        self.snapshot_loads.set(self.snapshot_loads.get() + 1);
        self.full_loads.set(self.full_loads.get() + 1);
        Store::load_snapshot(&self.inner, log)
    }
    fn load_snapshot_of(
        &self,
        log: LogDetail,
        paths: &[PathBuf],
    ) -> Result<Option<WorkspaceSnapshot>, String> {
        self.snapshot_loads.set(self.snapshot_loads.get() + 1);
        self.loaded.borrow_mut().extend(paths.iter().cloned());
        Store::load_snapshot_of(&self.inner, log, paths)
    }
    fn dirty_candidates(&self) -> Result<(Vec<PathBuf>, usize), String> {
        Store::dirty_candidates(&self.inner)
    }
    fn state_seq(&self) -> Result<u64, String> {
        Store::state_seq(&self.inner)
    }
    fn load_client_sessions(&self) -> Result<Vec<(String, serde_json::Value)>, String> {
        Store::load_client_sessions(&self.inner)
    }
    fn apply(&mut self, delta: &PersistDelta) -> Result<(), String> {
        self.wrote |= !delta.is_empty();
        self.inner.apply(delta)
    }
    fn append_events(&mut self, events: &[(u64, Event)]) -> Result<(), String> {
        self.wrote |= !events.is_empty();
        Store::append_events(&mut self.inner, events)
    }
}

fn read_only_requests() -> Vec<Request> {
    vec![
        Request::Status { json: false },
        Request::Log {
            limit: 5,
            json: false,
            by: None,
            path: None,
        },
        Request::Agents { json: false },
        Request::Diff {
            path: None,
            tx_id: None,
            by: None,
        },
        Request::NetDiff {
            by: None,
            path: None,
        },
        Request::Snapshot {
            session: None,
            limit: 5,
            by: None,
        },
    ]
}

fn writing_requests() -> Vec<Request> {
    vec![
        Request::Peek {
            path: "src/a.txt".into(),
            start: Some(1),
            end: Some(2),
            block: None,
            actor: ACTOR.into(),
        },
        exec_upper_beta(),
        Request::Undo {
            tx_id: None,
            actor: ACTOR.into(),
        },
        commit_all(),
        Request::Reload { paths: Vec::new() },
        Request::PutClientState {
            session: "s1".into(),
            state: serde_json::json!({}),
        },
    ]
}

#[test]
fn every_read_only_request_reads_and_leaves_no_write() {
    let root = staged_root("read-only-kinds");
    for req in read_only_requests() {
        let label = format!("{req:?}");
        let mut store = Recording::new(root.store());
        let handled = root.run_on(&mut store, req).expect("handle request");
        assert_eq!(store.begins, ["begin_read"], "{label}");
        assert!(!store.wrote, "{label} saved a delta");
        assert!(handled.events.is_empty(), "{label} recorded events");
    }
}

#[test]
fn every_other_request_takes_the_write_lock() {
    let root = staged_root("writing-kinds");
    for req in writing_requests() {
        let label = format!("{req:?}");
        let mut store = Recording::new(root.store());
        root.run_on(&mut store, req).expect("handle request");
        assert_eq!(store.begins, ["begin"], "{label}");
    }
}

#[test]
fn put_client_state_loads_no_snapshot_and_saves_the_session() {
    let root = staged_root("put-state");
    let state = serde_json::json!({ "cursor": 7 });
    let mut store = Recording::new(root.store());
    let put = Request::PutClientState {
        session: "s1".into(),
        state: state.clone(),
    };
    let resp = root.run_on(&mut store, put).expect("put").response;
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(
        store.snapshot_loads.get(),
        0,
        "PutClientState loaded a snapshot"
    );

    let snapshot = root.run(Request::Snapshot {
        session: Some("s1".into()),
        limit: 5,
        by: None,
    });
    let data = snapshot.data.expect("snapshot payload");
    assert_eq!(data["client_state"], state);
}

#[test]
fn a_request_that_uses_the_workspace_loads_a_snapshot() {
    let root = staged_root("load-count");
    let mut store = Recording::new(root.store());
    root.run_on(&mut store, Request::Status { json: false })
        .expect("status");
    assert_eq!(store.snapshot_loads.get(), 1);
}

#[test]
fn status_commit_and_diff_load_only_the_staged_buffers() {
    let root = TempRoot::new("narrow-load");
    for name in ["b", "c"] {
        fs::write(root.dir.join(format!("src/{name}.txt")), ORIGINAL).expect("write fixture");
    }
    let all_three = Request::Exec {
        program: "sub\n  file\n    | src/a.txt\n    | src/b.txt\n    | src/c.txt\n  target\n    | all lines\n  find\n    | beta\n  with\n    | BETA\n  expect\n    | 3\nend\n".into(),
        actor: ACTOR.into(),
        intent: "upper beta".into(),
        diff: false,
    };
    assert_eq!(root.run(all_three).exit_code, 0);
    assert_eq!(root.run(commit_all()).exit_code, 0);
    let staged = root.run(replace_line(ACTOR, "BETA", "Beta"));
    assert_eq!(staged.exit_code, 0, "{}", staged.output);

    let status = root.run(Request::Status { json: false });
    assert!(
        status
            .output
            .contains("open: 3  dirty: 1  staged_tx: 1\n  M src/a.txt@v3\n"),
        "{}",
        status.output
    );
    let clean_diff = root.run(Request::Diff {
        path: Some("src/b.txt".into()),
        tx_id: None,
        by: None,
    });
    assert_eq!(clean_diff.output, "");
    let clean_commit = root.run(Request::Commit {
        paths: vec!["src/b.txt".into()],
        actor: ACTOR.into(),
        json: false,
        all: false,
    });
    assert_eq!(clean_commit.output, "nothing to commit\n");
    let diff = Request::Diff {
        path: None,
        tx_id: None,
        by: None,
    };
    for req in [Request::Status { json: false }, diff, commit_all()] {
        let label = format!("{req:?}");
        let mut store = Recording::new(root.store());
        let resp = root
            .run_on(&mut store, req)
            .expect("handle request")
            .response;
        assert_eq!(resp.exit_code, 0, "{label}: {}", resp.output);
        assert!(
            resp.output.contains("src/a.txt"),
            "{label}: {}",
            resp.output
        );
        assert!(
            !resp.output.contains("src/b.txt"),
            "{label}: {}",
            resp.output
        );
        assert_eq!(store.full_loads.get(), 0, "{label} loaded every buffer");
        assert_eq!(
            *store.loaded.borrow(),
            [PathBuf::from("src/a.txt")],
            "{label} loaded a clean buffer"
        );
    }
}

/// Run `req` while another connection holds the write lock for `hold`.
/// Return how long the request took.
fn time_behind_writer(root: &TempRoot, hold: Duration, req: Request) -> Duration {
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let path = root.dir.join("state.db");
    let holder = thread::spawn(move || {
        let mut store = SqliteStore::open(&path).expect("holder open");
        store.begin().expect("holder begin");
        locked_tx.send(()).expect("signal the lock");
        release_rx.recv().expect("wait for release");
        store.commit().expect("holder commit");
    });
    locked_rx.recv().expect("the holder has the lock");
    let releaser = thread::spawn(move || {
        thread::sleep(hold);
        release_tx.send(()).expect("release the lock");
    });
    let started = Instant::now();
    let resp = root.run(req);
    let waited = started.elapsed();
    releaser.join().expect("releaser thread");
    holder.join().expect("holder thread");
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    waited
}

#[test]
fn a_read_only_request_does_not_wait_for_the_write_lock() {
    let root = staged_root("read-behind-writer");
    let hold = Duration::from_millis(600);
    let waited = time_behind_writer(&root, hold, Request::Status { json: false });
    assert!(waited < hold / 2, "status waited {waited:?} for the lock");
}

#[test]
fn a_write_request_waits_for_the_write_lock() {
    let root = staged_root("write-behind-writer");
    let hold = Duration::from_millis(600);
    let peek = Request::Peek {
        path: "src/a.txt".into(),
        start: Some(1),
        end: Some(2),
        block: None,
        actor: ACTOR.into(),
    };
    let waited = time_behind_writer(&root, hold, peek);
    assert!(waited >= hold / 2, "peek took only {waited:?}");
}

fn find_for(actor: &str, pattern: &str) -> Request {
    Request::Find {
        pattern: pattern.into(),
        paths: Vec::new(),
        max: 10,
        actor: actor.into(),
    }
}

#[test]
fn a_find_walks_in_a_read_transaction_and_writes_only_its_event() {
    let root = TempRoot::new("find-read");
    // A first find saves the read, so the second has only its event to save.
    root.run(find_for(ACTOR, "beta"));
    let mut store = Recording::new(root.store());
    let handled = root
        .run_on(&mut store, find_for(ACTOR, "beta"))
        .expect("find");
    assert!(
        handled.response.output.contains("beta"),
        "{}",
        handled.response.output
    );
    // The walk runs under the read transaction; the write only saves the event.
    assert_eq!(store.begins, ["begin_read", "begin"]);
    assert!(matches!(
        handled.events.as_slice(),
        [(_, Event::Find { hits: 1, .. })]
    ));
}

#[test]
fn a_find_that_has_a_read_to_save_runs_again_as_a_write() {
    let root = staged_root("find-write");
    let mut store = Recording::new(root.store());
    let resp = root
        .run_on(&mut store, find_for("reader", "BETA"))
        .expect("find")
        .response;
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(store.begins, ["begin_read", "begin"]);
    let reads = root.snapshot().reads;
    assert!(
        reads.iter().any(|(actor, _, _, _)| actor == "reader"),
        "{reads:?}"
    );
}

/// Another process runs `tx reload` between the probe of a find and the
/// write transaction that saves its reads. The reads name versions that
/// the reload replaced, so the find must run again.
#[test]
fn a_find_runs_again_when_the_state_moved_after_its_probe() {
    let root = staged_root("find-race");
    let mut store = Recording::new(root.store());
    let dir = root.dir.clone();
    store.before_begin = Some(Box::new(move || {
        let mut other = SqliteStore::open(&dir.join("state.db")).expect("open");
        let files = OsFileStore::new(&dir).expect("open file store");
        let reload = Request::Reload { paths: Vec::new() };
        handle(files, &mut other, reload).expect("reload");
    }));
    let resp = root
        .run_on(&mut store, find_for("reader", "alpha"))
        .expect("find")
        .response;
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(store.begins, ["begin_read", "begin", "begin"]);
    let snapshot = root.snapshot();
    for (actor, rel, version, _) in &snapshot.reads {
        let buffer = snapshot.buffers.iter().find(|buf| &buf.rel_path == rel);
        let current = buffer.map_or(1, |buf| buf.version);
        assert_eq!(*version, current, "{actor} kept a read of an old {rel:?}");
    }
}

/// A reload that drops a clean row reverts no staged tx, so it records no
/// event. It must still make the find run again: the row restarts at v1
/// and the saved read would name a version of the old row.
#[test]
fn a_find_runs_again_when_a_reload_drops_a_clean_row_after_its_probe() {
    let root = staged_root("find-race-clean");
    assert_eq!(root.run(commit_all()).exit_code, 0);
    let mut store = Recording::new(root.store());
    let dir = root.dir.clone();
    store.before_begin = Some(Box::new(move || {
        fs::remove_file(dir.join("src/a.txt")).expect("delete fixture");
        let mut other = SqliteStore::open(&dir.join("state.db")).expect("open");
        let files = OsFileStore::new(&dir).expect("open file store");
        let reload = Request::Reload { paths: Vec::new() };
        handle(files, &mut other, reload).expect("reload");
    }));
    root.run_on(&mut store, find_for("reader", "alpha"))
        .expect("find");
    assert_eq!(store.begins, ["begin_read", "begin", "begin"]);
    let reads = root.snapshot().reads;
    assert!(reads.is_empty(), "a read outlived its row: {reads:?}");
}

/// A file store that tries to take the write lock on a second connection
/// while the request walks the tree.
struct WalkSpy {
    inner: OsFileStore,
    db: PathBuf,
    writer_got_in: Arc<AtomicBool>,
}

impl FileStore for WalkSpy {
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
    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
        self.inner.write_atomic(rel, bytes)
    }
    fn list_files(&self, search_roots: &[PathBuf]) -> Vec<PathBuf> {
        let conn = Connection::open(&self.db).expect("spy open");
        conn.busy_timeout(Duration::ZERO).expect("spy timeout");
        let got_in = conn.execute_batch("BEGIN IMMEDIATE; COMMIT;").is_ok();
        self.writer_got_in.store(got_in, Ordering::SeqCst);
        self.inner.list_files(search_roots)
    }
}

#[test]
fn another_writer_gets_in_while_a_find_walks_the_tree() {
    let root = TempRoot::new("find-walk");
    let mut store = root.store();
    let writer_got_in = Arc::new(AtomicBool::new(false));
    let files = WalkSpy {
        inner: OsFileStore::new(&root.dir).expect("open file store"),
        db: root.dir.join("state.db"),
        writer_got_in: Arc::clone(&writer_got_in),
    };
    let resp = handle(files, &mut store, find_for(ACTOR, "beta"))
        .expect("find")
        .response;
    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert!(
        writer_got_in.load(Ordering::SeqCst),
        "the find held the write lock during its walk"
    );
}

#[test]
fn a_file_staged_before_a_crash_at_commit_is_stale_until_reload() {
    let root = staged_root("crash-reload");
    let _ = root.run_on(&mut CrashAtCommit(root.store()), commit_all());
    let peek = Request::Peek {
        path: "src/a.txt".into(),
        start: Some(1),
        end: Some(1),
        block: None,
        actor: ACTOR.into(),
    };
    let stale = root.run(peek.clone());
    assert_eq!(stale.exit_code, 4, "{}", stale.output);
    assert!(stale.output.contains("tx reload"), "{}", stale.output);

    let reload = root.run(Request::Reload {
        paths: vec!["src/a.txt".into()],
    });
    assert_eq!(reload.exit_code, 0, "{}", reload.output);
    let after = root.run(peek);
    assert_eq!(after.exit_code, 0, "{}", after.output);
    assert_eq!(root.disk(), EDITED);
}
