//! Behaviour that every `Store` adapter must keep. Each check is generic over
//! the port and runs here against SQLite.

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tx_app::{InverseSplice, LogDetail, PersistDelta, Store, TxRecord, TxStatus};
use tx_domain::buffer::Buffer;
use tx_domain::protocol::{Event, StampedEvent};
use tx_store_sqlite::{EVENT_LIMIT, SqliteStore};

type Open<S> = fn(&Path) -> S;

const KILLED_WRITER_DB: &str = "TX_STORE_KILLED_WRITER_DB";
const KILLED_WRITER_READY: &str = "uncommitted write applied";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDb {
    dir: PathBuf,
}

impl TempDb {
    fn new(label: &str) -> Self {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tx-store-conformance-{label}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("state.db")
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sqlite(path: &Path) -> SqliteStore {
    SqliteStore::open(path).expect("open sqlite store")
}

fn write<S: Store>(store: &mut S, delta: &PersistDelta) {
    store.begin().expect("begin");
    store.apply(delta).expect("apply");
    store.commit().expect("commit");
}

fn buffer(path: &str, text: &str) -> Buffer {
    Buffer::from_bytes(PathBuf::from(path), text.as_bytes()).expect("buffer")
}

fn record(id: u64, path: &str) -> TxRecord {
    TxRecord {
        id,
        actor: "agent-a".into(),
        intent: format!("edit {id}"),
        script: String::new(),
        status: TxStatus::Staged,
        files: vec![PathBuf::from(path)],
        added: 1,
        removed: 1,
        staged_at_ms: 0,
        done_at_ms: 0,
        diff: format!("--- a/{path}\n+++ b/{path}\n"),
        inverse_ops: vec![InverseSplice {
            path: PathBuf::from(path),
            start: 1,
            inserted_len: 1,
            removed_lines: vec!["old".into()],
            style: None,
        }],
    }
}

fn next_tx_id_delta(next_tx_id: u64) -> PersistDelta {
    PersistDelta {
        next_tx_id: Some(next_tx_id),
        ..PersistDelta::default()
    }
}

fn edit_delta(next_tx_id: u64, path: &str) -> PersistDelta {
    let mut delta = next_tx_id_delta(next_tx_id);
    delta
        .upsert_buffers
        .insert(PathBuf::from(path), buffer(path, "new\n"));
    delta
        .upsert_tx_log
        .insert(next_tx_id - 1, record(next_tx_id - 1, path));
    delta
}

fn next_tx_id<S: Store>(store: &S) -> u64 {
    let snapshot = store.load_snapshot(LogDetail::Summary).expect("load");
    snapshot.map_or(0, |snapshot| snapshot.next_tx_id)
}

fn event(tx_id: u64) -> Event {
    Event::TxReverted {
        tx_id,
        actor: "agent-a".into(),
    }
}

fn append<S: Store>(store: &mut S, seqs: std::ops::RangeInclusive<u64>) {
    let mut events = Vec::new();
    for seq in seqs {
        events.push((seq, event(seq)));
    }
    store.begin().expect("begin");
    store.append_events(&events).expect("append");
    store.commit().expect("commit");
}

fn event_seqs(after: Option<Vec<StampedEvent>>) -> Vec<u64> {
    let Some(events) = after else {
        panic!("expected events, got a gap");
    };
    let mut seqs = Vec::new();
    for stamped in events {
        let Event::TxReverted { tx_id, .. } = stamped.event else {
            panic!("event changed on the way through the store");
        };
        assert_eq!(stamped.seq, tx_id);
        seqs.push(stamped.seq);
    }
    seqs
}

fn rolled_back_delta_leaves_nothing<S: Store>(open: Open<S>) {
    let db = TempDb::new("rollback");
    let mut store = open(&db.path());
    write(&mut store, &next_tx_id_delta(5));

    store.begin().expect("begin");
    store.apply(&edit_delta(6, "a.txt")).expect("apply");
    store.rollback().expect("rollback");

    let snapshot = open(&db.path())
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(snapshot.next_tx_id, 5);
    assert!(snapshot.buffers.is_empty());
    assert!(snapshot.tx_log.is_empty());
}

fn writes_without_begin_are_refused(open: Open<SqliteStore>) {
    let db = TempDb::new("no-begin");
    let mut store = open(&db.path());

    assert!(store.apply(&edit_delta(2, "a.txt")).is_err());
    assert!(store.append_events(&[(1, event(1))]).is_err());

    assert!(
        store
            .load_snapshot(LogDetail::Full)
            .expect("load")
            .is_none()
    );
    assert!(
        store
            .stamped_events_after(0)
            .expect("events")
            .is_some_and(|events| events.is_empty())
    );
}

fn racing_writers_both_commit_in_order<S: Store + 'static>(open: Open<S>) {
    let db = TempDb::new("race");
    let path = db.path();
    write(&mut open(&path), &next_tx_id_delta(10));

    let (locked_tx, locked_rx) = mpsc::channel();
    let first_path = path.clone();
    let first = thread::spawn(move || {
        let mut store = open(&first_path);
        store.begin().expect("first begin");
        locked_tx.send(()).expect("signal the lock");
        thread::sleep(Duration::from_millis(200));
        let seen = next_tx_id(&store);
        store
            .apply(&next_tx_id_delta(seen + 1))
            .expect("first apply");
        store.commit().expect("first commit");
        seen
    });

    locked_rx.recv().expect("first writer holds the lock");
    let mut second = open(&path);
    second.begin().expect("second begin waits for the lock");
    let seen_second = next_tx_id(&second);
    second
        .apply(&next_tx_id_delta(seen_second + 1))
        .expect("second apply");
    second.commit().expect("second commit");

    assert_eq!(first.join().expect("first writer"), 10);
    assert_eq!(
        seen_second, 11,
        "the second writer must see the first commit"
    );
    assert_eq!(next_tx_id(&open(&path)), 12);
}

fn read_transaction_skips_the_write_lock<S: Store>(open: Open<S>) {
    let db = TempDb::new("read-lock");
    let path = db.path();
    write(&mut open(&path), &next_tx_id_delta(10));
    let mut writer = open(&path);
    writer.begin().expect("writer begin");
    writer.apply(&next_tx_id_delta(11)).expect("writer apply");

    let mut reader = open(&path);
    let started = Instant::now();
    reader
        .begin_read()
        .expect("a read begins while a writer holds the lock");
    let seen = next_tx_id(&reader);
    reader.commit().expect("read commit");
    let waited = started.elapsed();
    writer.commit().expect("writer commit");

    assert_eq!(seen, 10, "a reader must not see an uncommitted write");
    assert!(
        waited < Duration::from_secs(1),
        "the read waited {waited:?}"
    );
}

/// Child process body: hold an uncommitted write until the parent kills it.
fn hold_uncommitted_write<S: Store>(open: Open<S>, path: &Path) {
    let mut store = open(path);
    store.begin().expect("begin");
    store.apply(&edit_delta(99, "a.txt")).expect("apply");
    println!("{KILLED_WRITER_READY}");
    loop {
        thread::sleep(Duration::from_secs(1));
    }
}

fn killed_writer_leaves_the_last_commit<S: Store>(open: Open<S>, child_test: &str) {
    let db = TempDb::new("killed");
    let path = db.path();
    write(&mut open(&path), &edit_delta(5, "kept.txt"));

    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--ignored", "--exact", child_test, "--nocapture"])
        .env(KILLED_WRITER_DB, &path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn writer");
    let stdout = child.stdout.take().expect("child stdout");
    let mut ready = false;
    for line in BufReader::new(stdout).lines() {
        if line.expect("read child").contains(KILLED_WRITER_READY) {
            ready = true;
            break;
        }
    }
    assert!(ready, "child writer never applied its write");
    child.kill().expect("kill writer");
    child.wait().expect("reap writer");

    let snapshot = open(&path)
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(snapshot.next_tx_id, 5);
    assert_eq!(snapshot.buffers.len(), 1);
    assert_eq!(snapshot.buffers[0].rel_path, PathBuf::from("kept.txt"));
    let ids: Vec<u64> = snapshot.tx_log.iter().map(|record| record.id).collect();
    assert_eq!(ids, vec![4]);
}

fn events_after_returns_exactly_the_later_events(open: Open<SqliteStore>) {
    let db = TempDb::new("events");
    let mut store = open(&db.path());
    append(&mut store, 1..=3);
    append(&mut store, 4..=6);

    assert_eq!(
        event_seqs(store.stamped_events_after(0).expect("all")),
        vec![1, 2, 3, 4, 5, 6]
    );
    assert_eq!(
        event_seqs(store.stamped_events_after(4).expect("tail")),
        vec![5, 6]
    );
    assert_eq!(
        event_seqs(store.stamped_events_after(6).expect("none")),
        Vec::<u64>::new()
    );
    assert_eq!(
        event_seqs(store.stamped_events_after(9).expect("ahead")),
        Vec::<u64>::new()
    );
}

fn state_seq_reads_the_counter_of_the_open_transaction<S: Store>(open: Open<S>) {
    let seq_delta = |seq| PersistDelta {
        state_seq: Some(seq),
        ..PersistDelta::default()
    };
    let db = TempDb::new("state-seq");
    let mut store = open(&db.path());
    assert_eq!(store.state_seq().expect("fresh"), 0);

    write(&mut store, &seq_delta(7));
    assert_eq!(store.state_seq().expect("committed"), 7);

    store.begin().expect("begin");
    store.apply(&seq_delta(9)).expect("apply");
    assert_eq!(store.state_seq().expect("in transaction"), 9);
    store.rollback().expect("rollback");
    assert_eq!(store.state_seq().expect("rolled back"), 7);
}

fn missing_events_report_a_gap(open: Open<SqliteStore>) {
    let db = TempDb::new("gap");
    let mut store = open(&db.path());
    append(&mut store, 5..=7);

    assert!(store.stamped_events_after(0).expect("old").is_none());
    assert!(store.stamped_events_after(3).expect("old").is_none());
    assert_eq!(
        event_seqs(store.stamped_events_after(4).expect("fresh")),
        vec![5, 6, 7]
    );
}

fn cursor_older_than_the_cap_reports_a_gap(open: Open<SqliteStore>, cap: u64) {
    let db = TempDb::new("cap");
    let mut store = open(&db.path());
    append(&mut store, 1..=cap + 5);

    assert!(store.stamped_events_after(4).expect("dropped").is_none());
    let kept = event_seqs(store.stamped_events_after(5).expect("kept"));
    assert_eq!(kept.len(), usize::try_from(cap).expect("cap fits"));
    assert_eq!(kept.first(), Some(&6));
    assert_eq!(kept.last(), Some(&(cap + 5)));
}

fn dropped_stale_buffer_is_deleted<S: Store>(open: Open<S>) {
    let db = TempDb::new("stale");
    let mut store = open(&db.path());
    let mut seed = next_tx_id_delta(1);
    seed.upsert_buffers
        .insert(PathBuf::from("stale.txt"), buffer("stale.txt", "old\n"));
    seed.upsert_buffers
        .insert(PathBuf::from("kept.txt"), buffer("kept.txt", "kept\n"));
    write(&mut store, &seed);

    let mut drop_stale = PersistDelta::default();
    drop_stale.delete_buffers.insert(PathBuf::from("stale.txt"));
    write(&mut store, &drop_stale);

    let snapshot = open(&db.path())
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot");
    let paths: Vec<PathBuf> = snapshot
        .buffers
        .iter()
        .map(|buf| buf.rel_path.clone())
        .collect();
    assert_eq!(paths, vec![PathBuf::from("kept.txt")]);
}

fn summary_load_leaves_out_diff_and_inverse_ops<S: Store>(open: Open<S>) {
    let db = TempDb::new("summary");
    let mut store = open(&db.path());
    write(&mut store, &edit_delta(2, "a.txt"));

    let summary = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot");
    let record = &summary.tx_log[0];
    assert_eq!((record.id, record.intent.as_str()), (1, "edit 1"));
    assert_eq!(record.files, vec![PathBuf::from("a.txt")]);
    assert_eq!(record.diff, "");
    assert!(record.inverse_ops.is_empty());

    let full = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(full.tx_log[0].diff, "--- a/a.txt\n+++ b/a.txt\n");
    assert_eq!(full.tx_log[0].inverse_ops.len(), 1);
}

/// Undo takes only a staged tx, so a finished tx keeps no inverse ops.
fn status_change_after_summary_load_keeps_diff_and_drops_inverse_ops<S: Store>(open: Open<S>) {
    let db = TempDb::new("summary-save");
    let mut store = open(&db.path());
    write(&mut store, &edit_delta(2, "a.txt"));

    let mut summary = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot");
    let mut record = summary.tx_log.remove(0);
    record.status = TxStatus::Committed;
    let mut delta = PersistDelta::default();
    delta.upsert_tx_log.insert(record.id, record);
    write(&mut store, &delta);

    let full = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(full.tx_log[0].status, TxStatus::Committed);
    assert_eq!(full.tx_log[0].diff, "--- a/a.txt\n+++ b/a.txt\n");
    assert!(full.tx_log[0].inverse_ops.is_empty());
}

fn scoped_load_returns_only_the_named_buffers<S: Store>(open: Open<S>) {
    let db = TempDb::new("scoped-load");
    let mut store = open(&db.path());
    write(&mut store, &edit_delta(2, "a.txt"));
    write(&mut store, &edit_delta(3, "b.txt"));

    let scoped = store
        .load_snapshot_of(LogDetail::Summary, &[PathBuf::from("b.txt")])
        .expect("load")
        .expect("snapshot");
    let paths: Vec<_> = scoped
        .buffers
        .iter()
        .map(|buf| buf.rel_path.clone())
        .collect();
    assert_eq!(paths, [PathBuf::from("b.txt")]);
    assert_eq!(scoped.next_tx_id, 3);
    assert_eq!(
        scoped.tx_log.len(),
        2,
        "the log does not depend on the paths"
    );

    let none = store
        .load_snapshot_of(LogDetail::Summary, &[])
        .expect("load")
        .expect("snapshot");
    assert!(none.buffers.is_empty());
}

#[test]
fn sqlite_scoped_load_returns_only_the_named_buffers() {
    scoped_load_returns_only_the_named_buffers(sqlite);
}

#[test]
fn sqlite_rolled_back_delta_leaves_nothing() {
    rolled_back_delta_leaves_nothing(sqlite);
}

#[test]
fn sqlite_writes_without_begin_are_refused() {
    writes_without_begin_are_refused(sqlite);
}

#[test]
fn sqlite_failing_write_inside_a_delta_leaves_nothing() {
    let db = TempDb::new("failing-write");
    let mut store = sqlite(&db.path());
    write(&mut store, &next_tx_id_delta(5));
    // The buffer row goes in before the tx row, so the failure hits mid-delta.
    rusqlite::Connection::open(db.path())
        .expect("open raw sqlite")
        .execute_batch(
            "CREATE TRIGGER fail_txs BEFORE INSERT ON txs
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .expect("add failing trigger");

    store.begin().expect("begin");
    let err = store
        .apply(&edit_delta(6, "a.txt"))
        .expect_err("apply fails");
    assert!(err.contains("disk full"), "got: {err}");
    store.rollback().expect("rollback");

    let snapshot = sqlite(&db.path())
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(snapshot.next_tx_id, 5);
    assert!(snapshot.buffers.is_empty());
}

#[test]
fn sqlite_racing_writers_both_commit_in_order() {
    racing_writers_both_commit_in_order(sqlite);
}

#[test]
fn sqlite_killed_writer_leaves_the_last_commit() {
    killed_writer_leaves_the_last_commit(sqlite, "sqlite_killed_writer_child");
}

#[test]
#[ignore = "child process of sqlite_killed_writer_leaves_the_last_commit"]
fn sqlite_killed_writer_child() {
    let Ok(path) = std::env::var(KILLED_WRITER_DB) else {
        return;
    };
    hold_uncommitted_write(sqlite, Path::new(&path));
}

#[test]
fn sqlite_events_after_returns_exactly_the_later_events() {
    events_after_returns_exactly_the_later_events(sqlite);
}

#[test]
fn sqlite_state_seq_reads_the_counter_of_the_open_transaction() {
    state_seq_reads_the_counter_of_the_open_transaction(sqlite);
}

#[test]
fn sqlite_missing_events_report_a_gap() {
    missing_events_report_a_gap(sqlite);
}

#[test]
fn sqlite_cursor_older_than_the_cap_reports_a_gap() {
    cursor_older_than_the_cap_reports_a_gap(sqlite, EVENT_LIMIT);
}

#[test]
fn sqlite_dropped_stale_buffer_is_deleted() {
    dropped_stale_buffer_is_deleted(sqlite);
}

#[test]
fn sqlite_summary_load_leaves_out_diff_and_inverse_ops() {
    summary_load_leaves_out_diff_and_inverse_ops(sqlite);
}

#[test]
fn sqlite_status_change_after_summary_load_keeps_diff_and_drops_inverse_ops() {
    status_change_after_summary_load_keeps_diff_and_drops_inverse_ops(sqlite);
}

#[test]
fn sqlite_read_transaction_skips_the_write_lock() {
    read_transaction_skips_the_write_lock(sqlite);
}
