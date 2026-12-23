use super::*;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

fn session_map(store: &SqliteStore) -> Result<BTreeMap<String, serde_json::Value>> {
    Ok(store.load_client_sessions()?.into_iter().collect())
}

fn temp_db_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    std::env::temp_dir().join(format!("tx_storage_{label}_{nanos}.db"))
}

fn seeded_snapshot(count: u64) -> WorkspaceSnapshot {
    let mut buffers = Vec::new();
    let mut tx_log = Vec::new();
    for index in 1..=count {
        let rel_path = PathBuf::from(format!("src/file_{index}.rs"));
        let mut buf = Buffer::from_bytes(rel_path.clone(), b"alpha\nbeta\n").expect("buf");
        buf.lines[0] = format!("ALPHA_{index}");
        buf.version = 2;
        buffers.push(buf);
        tx_log.push(TxRecord {
            id: index,
            actor: "agent-1".into(),
            intent: format!("edit {index}"),
            script: String::new(),
            status: TxStatus::Staged,
            files: vec![rel_path],
            added: 1,
            removed: 1,
            staged_at_ms: 0,
            done_at_ms: 0,
            diff: String::new(),
            inverse_ops: Vec::new(),
        });
    }
    WorkspaceSnapshot {
        next_tx_id: count + 1,
        state_seq: count * 2,
        buffers,
        tx_log,
        reads: Vec::new(),
    }
}

#[test]
fn migrations_are_idempotent_and_set_user_version() {
    let path = temp_db_path("migrate");
    let store = SqliteStore::open(&path).expect("open first");
    let version: u32 = store
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("query version");
    assert_eq!(version, SCHEMA_VERSION);
    drop(store);

    let reopened = SqliteStore::open(&path).expect("open second");
    let version_after: u32 = reopened
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("query version");
    assert_eq!(version_after, SCHEMA_VERSION);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn open_rejects_a_database_from_a_newer_version() {
    let path = temp_db_path("newer-db");
    drop(SqliteStore::open(&path).expect("open first"));
    rusqlite::Connection::open(&path)
        .expect("open sabotage conn")
        .execute_batch("PRAGMA user_version = 99;")
        .expect("set newer version");

    let err = SqliteStore::open(&path).err().expect("newer db must fail");
    let text = format!("{err:#}");
    assert!(text.contains("99") && text.contains('9'), "got: {text}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn snapshot_roundtrip_preserves_buffers_and_log() {
    let path = temp_db_path("roundtrip");
    let mut store = SqliteStore::open(&path).expect("open");
    assert!(
        store
            .load_snapshot(LogDetail::Full)
            .expect("empty load")
            .is_none()
    );

    let mut buf = Buffer::from_bytes(PathBuf::from("src/lib.rs"), b"alpha\nbeta\n").expect("buf");
    buf.lines[0] = "ALPHA".into();
    buf.version = 2;

    let snapshot = WorkspaceSnapshot {
        next_tx_id: 2,
        state_seq: 5,
        buffers: vec![buf],
        tx_log: vec![TxRecord {
            id: 1,
            actor: "agent-1".into(),
            intent: "uppercase alpha".into(),
            script: "replace(\n    files=[\"a.rs\"],\n)".into(),
            status: TxStatus::Staged,
            files: vec![PathBuf::from("src/lib.rs")],
            added: 1,
            removed: 1,
            staged_at_ms: 0,
            done_at_ms: 0,
            diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n".into(),
            inverse_ops: vec![InverseSplice {
                path: PathBuf::from("src/lib.rs"),
                start: 1,
                inserted_len: 1,
                removed_lines: vec!["alpha".into()],
                style: None,
            }],
        }],
        reads: Vec::new(),
    };

    store.save_snapshot(&snapshot).expect("save");
    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot exists");

    assert_eq!(loaded.next_tx_id, 2);
    assert_eq!(loaded.buffers.len(), 1);
    assert_eq!(loaded.buffers[0].lines, vec!["ALPHA", "beta"]);
    assert_eq!(loaded.buffers[0].base_version, 1);
    assert_eq!(loaded.buffers[0].version, 2);
    assert_eq!(loaded.tx_log.len(), 1);
    assert_eq!(loaded.tx_log[0].actor, "agent-1");
    assert_eq!(
        loaded.tx_log[0].script,
        "replace(\n    files=[\"a.rs\"],\n)"
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn incremental_buffer_and_tx_log_delta_only_touches_changed_rows() {
    let path = temp_db_path("incremental_delta");
    let mut store = SqliteStore::open(&path).expect("open");

    let snapshot = seeded_snapshot(20);
    store.save_snapshot(&snapshot).expect("initial save");

    let changed_path = PathBuf::from("src/file_5.rs");
    let mut updated_buf = Buffer::from_bytes(changed_path.clone(), b"alpha\nbeta\n").expect("buf");
    updated_buf.lines[0] = "UPDATED_5".into();
    updated_buf.version = 3;

    let new_record = TxRecord {
        id: 21,
        actor: "agent-2".into(),
        intent: "update file 5".into(),
        script: String::new(),
        status: TxStatus::Staged,
        files: vec![changed_path.clone()],
        added: 1,
        removed: 1,
        staged_at_ms: 0,
        done_at_ms: 0,
        diff: String::new(),
        inverse_ops: Vec::new(),
    };

    let mut delta = PersistDelta {
        next_tx_id: Some(22),
        ..PersistDelta::default()
    };
    delta.upsert_buffers.insert(changed_path, updated_buf);
    delta.upsert_tx_log.insert(21, new_record);

    let before = store.conn.total_changes();
    store.apply_delta(&delta).expect("incremental delta");
    let after = store.conn.total_changes();
    let row_changes = after - before;
    assert_eq!(
        row_changes, 3,
        "expected 3 row changes (counters + 1 buffer + 1 tx), got {row_changes}"
    );

    let mut delete_delta = PersistDelta::default();
    delete_delta
        .delete_buffers
        .insert(PathBuf::from("src/file_10.rs"));
    let before_del = store.conn.total_changes();
    store.apply_delta(&delete_delta).expect("delete delta");
    let after_del = store.conn.total_changes();
    assert_eq!(after_del - before_del, 1);

    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!(loaded.next_tx_id, 22);
    assert_eq!(loaded.buffers.len(), 19);
    assert_eq!(loaded.tx_log.len(), 21);
    let updated = loaded
        .buffers
        .iter()
        .find(|buf| buf.rel_path == Path::new("src/file_5.rs"))
        .expect("updated buffer present");
    assert_eq!(updated.version, 3);
    assert_eq!(updated.lines[0], "UPDATED_5");
    assert!(
        loaded
            .buffers
            .iter()
            .all(|buf| buf.rel_path != Path::new("src/file_10.rs"))
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn delete_finished_tx_before_drops_only_older_finished_rows() {
    let path = temp_db_path("delete_finished_tx_before");
    let mut store = SqliteStore::open(&path).expect("open");
    let mut snapshot = seeded_snapshot(5);
    for record in &mut snapshot.tx_log[1..] {
        record.status = TxStatus::Committed;
    }
    store.save_snapshot(&snapshot).expect("save");

    let delta = PersistDelta {
        delete_finished_tx_before: Some(4),
        ..PersistDelta::default()
    };
    store.apply_delta(&delta).expect("delta");

    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot exists");
    let ids: Vec<u64> = loaded.tx_log.iter().map(|record| record.id).collect();
    assert_eq!(ids, vec![1, 4, 5]);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn delete_tx_ids_removes_only_named_rows() {
    let path = temp_db_path("delete_tx_ids");
    let mut store = SqliteStore::open(&path).expect("open");
    store.save_snapshot(&seeded_snapshot(3)).expect("save");

    let delta = PersistDelta {
        delete_tx_ids: BTreeSet::from([2]),
        ..PersistDelta::default()
    };
    store.apply_delta(&delta).expect("delta");

    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot exists");
    let ids: Vec<u64> = loaded.tx_log.iter().map(|record| record.id).collect();
    assert_eq!(ids, vec![1, 3]);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn delta_persists_state_seq_and_client_sessions() {
    let path = temp_db_path("sessions");
    let mut store = SqliteStore::open(&path).expect("open");

    let mut first = PersistDelta {
        state_seq: Some(4),
        ..PersistDelta::default()
    };
    first.upsert_client_sessions.insert(
        "default".into(),
        serde_json::json!({"focus": "diff", "scroll": 7}),
    );

    let mut second = PersistDelta {
        state_seq: Some(9),
        ..PersistDelta::default()
    };
    second.upsert_client_sessions.insert(
        "default".into(),
        serde_json::json!({"focus": "transactions", "scroll": 12}),
    );
    second.upsert_client_sessions.insert(
        "side".into(),
        serde_json::json!({"focus": "diff", "scroll": 0}),
    );

    store.apply_delta(&first).expect("apply first delta");
    store.apply_delta(&second).expect("apply second delta");

    let reopened = SqliteStore::open(&path).expect("reopen");
    let loaded = reopened
        .load_snapshot(LogDetail::Full)
        .expect("load snapshot")
        .expect("snapshot exists");
    assert_eq!(loaded.state_seq, 9);

    let sessions = session_map(&reopened).expect("load sessions");
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions["default"]["scroll"], 12);
    assert_eq!(sessions["side"]["focus"], "diff");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn open_waits_for_busy_timeout_when_another_connection_holds_lock() {
    use std::sync::mpsc;
    use std::time::Duration;

    let path = temp_db_path("open_busy_timeout");
    let (locked_tx, locked_rx) = mpsc::channel();
    let holder_path = path.clone();

    let holder = thread::spawn(move || {
        let conn = Connection::open(&holder_path).expect("holder open");
        conn.execute_batch("BEGIN IMMEDIATE;")
            .expect("holder begin immediate");
        locked_tx.send(()).expect("signal lock acquired");
        thread::sleep(Duration::from_millis(150));
        conn.execute_batch("COMMIT;").expect("holder commit");
    });

    locked_rx.recv().expect("wait for lock");
    let open_result = SqliteStore::open(&path);
    holder.join().expect("holder thread");

    assert!(
        open_result.is_ok(),
        "SqliteStore::open should wait via busy_timeout instead of failing immediately: {:?}",
        open_result.err()
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn begin_waits_past_five_seconds_for_another_writer() {
    use std::sync::mpsc;

    let path = temp_db_path("begin_long_lock");
    let mut store = SqliteStore::open(&path).expect("open");
    let (locked_tx, locked_rx) = mpsc::channel();
    let holder_path = path.clone();

    // The holder keeps the write lock longer than the old 5 s busy timeout.
    let holder = thread::spawn(move || {
        let conn = Connection::open(&holder_path).expect("holder open");
        conn.execute_batch("BEGIN IMMEDIATE;")
            .expect("holder begin immediate");
        locked_tx.send(()).expect("signal lock acquired");
        thread::sleep(Duration::from_millis(6000));
        conn.execute_batch("COMMIT;").expect("holder commit");
    });

    locked_rx.recv().expect("wait for lock");
    let begin = store.begin();
    holder.join().expect("holder thread");

    assert_eq!(begin, Ok(()));
    store.commit().expect("commit");
    drop(store);
    let _ = std::fs::remove_file(&path);
}

/// A version 12 database with one row of each kind, as tx 0.10 saved it.
fn seed_v12(path: &Path) {
    let conn = Connection::open(path).expect("open raw");
    conn.execute_batch(include_str!("../tests/fixtures/v12_schema.sql"))
        .expect("build v12");
    conn.execute_batch(
        r#"PRAGMA user_version = 12;
        INSERT INTO meta (key, value) VALUES
            ('next_tx_id', '3'), ('state_seq', '7'), ('last_focus_json', '{}');
        INSERT INTO buffers (
            rel_path, disk_hash, version, trailing_newline, crlf, base_lines_json,
            lines_json, history_json, base_version, bom, at_ms
        ) VALUES
            ('src/clean.rs', 'h1', 1, 1, 0, '["a"]', '["a"]', '[]', 1, 0, 5),
            ('src/staged.rs', 'h2', 2, 1, 0, '["a"]', '["b"]', '[]', 1, 0, 5);
        INSERT INTO reads (actor, rel_path, version, at_ms)
            VALUES ('agent-1', 'src/staged.rs', 2, 5);
        INSERT INTO tx_log (
            id, actor, intent, status, files_json, added, removed, diff,
            inverse_ops_json, script, staged_at_ms, done_at_ms
        ) VALUES
            (1, 'agent-1', 'one', 'committed', '["src/clean.rs"]', 1, 1, 'd1',
             '[{"path":"src/clean.rs","start":1,"inserted_len":1,"removed_lines":["z"]}]',
             's1', 10, 11),
            (2, 'agent-1', 'two', 'staged', '["src/staged.rs"]', 1, 1, 'd2',
             '[{"path":"src/staged.rs","start":1,"inserted_len":1,"removed_lines":["a"]}]',
             's2', 12, 0);
        INSERT INTO events (seq, frame_json, at_ms) VALUES (7,
            '{"event":"focus","actor":"agent-1","path":"src/staged.rs","start":1,"end":1,"action":"peek"}',
            13);
        INSERT INTO client_sessions (session_id, state_json, updated_seq)
            VALUES ('default', '{"scroll":4}', 2);
        INSERT INTO recent_conflicts (actor, path, reason)
            VALUES ('bob', 'src/staged.rs', 'overlap');"#,
    )
    .expect("seed v12 rows");
}

#[test]
#[expect(clippy::too_many_lines, reason = "one upgrade check for every table")]
fn a_version_12_database_keeps_its_rows_after_the_upgrade() {
    let path = temp_db_path("upgrade_v12");
    seed_v12(&path);

    let store = SqliteStore::open(&path).expect("upgrade");
    assert_eq!(
        schema_version(&store.conn).expect("version"),
        SCHEMA_VERSION
    );
    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!((loaded.next_tx_id, loaded.state_seq), (3, 7));
    let mut lines: Vec<(String, Vec<String>)> = Vec::new();
    for buf in &loaded.buffers {
        lines.push((buf.rel_path.display().to_string(), buf.lines.clone()));
    }
    lines.sort();
    assert_eq!(
        lines,
        [
            ("src/clean.rs".to_string(), vec!["a".to_string()]),
            ("src/staged.rs".to_string(), vec!["b".to_string()]),
        ]
    );
    assert_eq!(
        loaded.reads,
        [(
            "agent-1".to_string(),
            PathBuf::from("src/staged.rs"),
            2,
            String::new()
        )]
    );
    assert_eq!(loaded.tx_log.len(), 2);
    assert_eq!(loaded.tx_log[0].diff, "d1");
    assert!(loaded.tx_log[0].inverse_ops.is_empty());
    assert_eq!(loaded.tx_log[1].inverse_ops.len(), 1);
    let events = store
        .stamped_events_after(6)
        .expect("events")
        .expect("no gap");
    assert_eq!(events.len(), 1);
    assert_eq!(
        session_map(&store).expect("sessions")["default"]["scroll"],
        4
    );

    let mut stmt = store
        .conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .expect("prepare");
    let mut tables: Vec<String> = Vec::new();
    let mut rows = stmt.query([]).expect("query");
    while let Some(row) = rows.next().expect("row") {
        tables.push(row.get(0).expect("name"));
    }
    // SQLite never drops sqlite_sequence, which recent_conflicts created.
    assert_eq!(
        tables,
        [
            "buffers",
            "client_sessions",
            "counters",
            "events",
            "reads",
            "sqlite_sequence",
            "txs"
        ]
    );
    drop(rows);
    drop(stmt);
    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_version_11_database_gets_tx_times_of_zero() {
    let path = temp_db_path("upgrade_v11");
    let v11 = include_str!("../tests/fixtures/v12_schema.sql")
        .split("-- 0012_tx_time.sql")
        .next()
        .expect("v11 part");
    Connection::open(&path)
        .expect("open raw")
        .execute_batch(&format!(
            r"{v11}
            PRAGMA user_version = 11;
            INSERT INTO meta (key, value) VALUES ('next_tx_id', '2');
            INSERT INTO tx_log (
                id, actor, intent, status, files_json, added, removed, diff,
                inverse_ops_json, script
            ) VALUES (1, 'agent-1', 'one', 'committed', '[]', 0, 0, '', '[]', 's1');"
        ))
        .expect("seed v11");

    let store = SqliteStore::open(&path).expect("upgrade");
    let loaded = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!(loaded.next_tx_id, 2);
    assert_eq!(loaded.tx_log.len(), 1);
    assert_eq!(loaded.tx_log[0].script, "s1");
    assert_eq!(
        (loaded.tx_log[0].staged_at_ms, loaded.tx_log[0].done_at_ms),
        (0, 0)
    );
    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn open_refuses_a_database_older_than_version_11() {
    let path = temp_db_path("older-db");
    Connection::open(&path)
        .expect("open raw")
        .execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY); PRAGMA user_version = 10;")
        .expect("set v10");

    let err = SqliteStore::open(&path).err().expect("older db must fail");
    let text = format!("{err:#}");
    assert!(text.contains("cannot upgrade"), "got: {text}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_clean_buffer_stores_no_copy_of_its_lines() {
    let path = temp_db_path("clean_lines");
    let mut store = SqliteStore::open(&path).expect("open");
    let clean = PathBuf::from("src/clean.rs");
    let staged = PathBuf::from("src/staged.rs");
    let mut edited = Buffer::from_bytes(staged.clone(), b"alpha\n").expect("buffer");
    edited.lines[0] = "beta".into();
    edited.version = 2;
    let mut delta = PersistDelta::default();
    delta.upsert_buffers.insert(
        clean.clone(),
        Buffer::from_bytes(clean, b"alpha\n").expect("buffer"),
    );
    delta.upsert_buffers.insert(staged, edited);
    store.apply_delta(&delta).expect("save");

    let stored: Vec<(String, Option<String>)> = {
        let mut stmt = store
            .conn
            .prepare("SELECT rel_path, lines_json FROM buffers ORDER BY rel_path")
            .expect("prepare");
        let mut rows = stmt.query([]).expect("query");
        let mut stored = Vec::new();
        while let Some(row) = rows.next().expect("row") {
            stored.push((row.get(0).expect("path"), row.get(1).expect("lines")));
        }
        stored
    };
    assert_eq!(
        stored,
        [
            ("src/clean.rs".to_string(), None),
            ("src/staged.rs".to_string(), Some(r#"["beta"]"#.to_string())),
        ]
    );
    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot exists");
    let clean_buf = loaded
        .buffers
        .iter()
        .find(|buf| buf.rel_path == Path::new("src/clean.rs"))
        .expect("clean buffer");
    assert_eq!(clean_buf.lines, vec!["alpha"]);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn delete_and_revive_client_sessions_apply_in_order() {
    let path = temp_db_path("delete_client_sessions");
    let mut store = SqliteStore::open(&path).expect("open");

    let mut seed = PersistDelta::default();
    seed.upsert_client_sessions
        .insert("keep".into(), serde_json::json!({"scroll": 1}));
    seed.upsert_client_sessions
        .insert("drop_me".into(), serde_json::json!({"scroll": 2}));
    seed.upsert_client_sessions
        .insert("revive".into(), serde_json::json!({"scroll": 3}));
    store.apply_delta(&seed).expect("seed sessions");

    let mut delete_step = PersistDelta::default();
    delete_step.delete_client_sessions.insert("drop_me".into());
    delete_step.delete_client_sessions.insert("revive".into());

    let mut revive_step = PersistDelta::default();
    revive_step
        .upsert_client_sessions
        .insert("revive".into(), serde_json::json!({"scroll": 99}));

    store.apply_delta(&delete_step).expect("apply delete step");
    store.apply_delta(&revive_step).expect("apply revive step");
    let sessions = session_map(&store).expect("load sessions");
    assert_eq!(sessions.len(), 2);
    assert!(sessions.contains_key("keep"));
    assert!(!sessions.contains_key("drop_me"));
    assert_eq!(sessions["revive"]["scroll"], 99);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn load_client_sessions_caps_at_max_and_orders_by_recency() {
    let path = temp_db_path("bounded_client_sessions");
    let mut store = SqliteStore::open(&path).expect("open");

    let total = MAX_CLIENT_SESSIONS + 10;
    for index in 0..total {
        let mut delta = PersistDelta::default();
        delta.upsert_client_sessions.insert(
            format!("sess-{index:03}"),
            serde_json::json!({"index": index}),
        );
        store.apply_delta(&delta).expect("insert session");
    }

    // Touch the very first session so it becomes the most recent.
    let mut touch = PersistDelta::default();
    touch.upsert_client_sessions.insert(
        "sess-000".into(),
        serde_json::json!({"index": 0, "touched": true}),
    );
    store.apply_delta(&touch).expect("touch sess-000");

    let ordered = store.load_client_sessions().expect("load ordered sessions");
    assert_eq!(ordered.len(), MAX_CLIENT_SESSIONS);
    assert_eq!(ordered.first().expect("oldest").0, "sess-011");
    assert_eq!(ordered.last().expect("newest").0, "sess-000");

    let map = session_map(&store).expect("load map sessions");
    assert_eq!(map.len(), MAX_CLIENT_SESSIONS);
    assert!(map.contains_key("sess-000"));
    assert!(!map.contains_key("sess-001"));
    assert!(!map.contains_key("sess-010"));
    assert!(map.contains_key("sess-011"));

    let _ = std::fs::remove_file(&path);
}

#[test]
fn buffer_upsert_rewrites_base_lines_only_when_the_base_changes() {
    let path = temp_db_path("base_lines_write");
    let mut store = SqliteStore::open(&path).expect("open");
    let rel_path = PathBuf::from("src/a.rs");
    let mut buf = Buffer::from_bytes(rel_path.clone(), b"alpha\n").expect("buf");
    let mut delta = PersistDelta::default();
    delta.upsert_buffers.insert(rel_path.clone(), buf.clone());
    store.apply_delta(&delta).expect("insert");
    store
        .conn
        .execute_batch("UPDATE buffers SET base_lines_json = '[\"kept\"]';")
        .expect("mark stored base");

    buf.lines[0] = "beta".into();
    buf.version = 2;
    delta.upsert_buffers.insert(rel_path.clone(), buf.clone());
    store.apply_delta(&delta).expect("edit");
    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(*loaded.buffers[0].base_lines, vec!["kept"]);
    assert_eq!(loaded.buffers[0].lines, vec!["beta"]);

    buf.version = 3;
    buf.base_version = 2;
    delta.upsert_buffers.insert(rel_path, buf);
    store.apply_delta(&delta).expect("commit");
    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(*loaded.buffers[0].base_lines, vec!["alpha"]);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn buffer_base_version_survives_sqlite_roundtrip() {
    let path = temp_db_path("base_version_roundtrip");
    let mut store = SqliteStore::open(&path).expect("open");

    let mut buf = Buffer::from_bytes(PathBuf::from("src/lib.rs"), b"alpha\nbeta\n").expect("buf");
    buf.lines[0] = "ALPHA".into();
    buf.base_version = 3;
    buf.version = 4;

    let snapshot = WorkspaceSnapshot {
        next_tx_id: 2,
        state_seq: 1,
        buffers: vec![buf],
        tx_log: Vec::new(),
        reads: Vec::new(),
    };

    store.save_snapshot(&snapshot).expect("save");
    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!(loaded.buffers.len(), 1);
    assert_eq!(loaded.buffers[0].base_version, 3);
    assert_eq!(loaded.buffers[0].version, 4);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn bom_survives_sqlite_roundtrip() {
    let path = temp_db_path("bom_roundtrip");
    let mut store = SqliteStore::open(&path).expect("open");
    let buf = Buffer::from_bytes(PathBuf::from("a.py"), b"\xEF\xBB\xBF# header\n").expect("buf");
    let mut delta = PersistDelta::default();
    delta.upsert_buffers.insert(PathBuf::from("a.py"), buf);
    store.apply_delta(&delta).expect("save");
    let loaded = store
        .load_snapshot(LogDetail::Full)
        .expect("load")
        .expect("snapshot");
    assert_eq!(loaded.buffers[0].to_bytes(), b"\xEF\xBB\xBF# header\n");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn reads_roundtrip_and_outlive_their_buffer() {
    let path = temp_db_path("reads");
    let mut store = SqliteStore::open(&path).expect("open");
    let rel = PathBuf::from("src/lib.rs");
    let mut delta = PersistDelta::default();
    delta.upsert_buffers.insert(
        rel.clone(),
        Buffer::from_bytes(rel.clone(), b"alpha\n").expect("buffer"),
    );
    delta
        .upsert_reads
        .insert(("agent-1".into(), rel.clone()), (3, "hash".into()));
    store.apply_delta(&delta).expect("write read");
    let loaded = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!(
        loaded.reads,
        [("agent-1".to_string(), rel.clone(), 3, "hash".to_string())]
    );

    let mut drop_buffer = PersistDelta::default();
    drop_buffer.delete_buffers.insert(rel);
    store.apply_delta(&drop_buffer).expect("delete buffer");
    let reads = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .map_or_default(|snapshot| snapshot.reads);
    // The next row for the path needs them to jump past the old versions.
    assert_eq!(reads.len(), 1, "{reads:?}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_version_14_database_loads_its_buffers_as_not_deleted() {
    let path = temp_db_path("upgrade_v14");
    let conn = Connection::open(&path).expect("open raw");
    conn.execute_batch(include_str!("../tests/fixtures/v13_schema.sql"))
        .expect("build v13");
    conn.execute_batch(V14_READ_HASH).expect("build v14");
    conn.execute_batch(
        "PRAGMA user_version = 14;
        INSERT INTO buffers VALUES
            ('a.rs', 'h', 1, 2, 1, 0, 0, '[\"x\"]', '[]', '[]', 5);",
    )
    .expect("seed v14 rows");
    drop(conn);

    let mut store = SqliteStore::open(&path).expect("upgrade");
    let load = |store: &SqliteStore| {
        let loaded = store.load_snapshot(LogDetail::Summary).expect("load");
        loaded.expect("snapshot exists").buffers.remove(0)
    };
    let mut buf = load(&store);
    assert!(!buf.deleted && buf.mode.is_none() && buf.lines.is_empty());
    // The marks survive a save, on a row that exists and back again.
    for (deleted, mode) in [(true, None), (false, Some(0o755)), (false, None)] {
        buf.deleted = deleted;
        buf.mode = mode;
        buf.bom = mode.is_some();
        let mut delta = PersistDelta::default();
        delta
            .upsert_buffers
            .insert(buf.rel_path.clone(), buf.clone());
        store.apply_delta(&delta).expect("save");
        let saved = load(&store);
        assert_eq!((saved.deleted, saved.style()), (deleted, buf.style()));
    }
    let _ = std::fs::remove_file(&path);
}

/// The first tx that stored a read disk hash. A read of an older database
/// has an empty hash, which means that it has none to compare.
#[test]
fn a_version_13_database_keeps_its_reads_with_an_empty_hash() {
    let path = temp_db_path("upgrade_v13");
    let conn = Connection::open(&path).expect("open raw");
    conn.execute_batch(include_str!("../tests/fixtures/v13_schema.sql"))
        .expect("build v13");
    conn.execute_batch(
        "PRAGMA user_version = 13;
        INSERT INTO reads (actor, rel_path, version, at_ms)
            VALUES ('agent-1', 'src/a.rs', 2, 5);",
    )
    .expect("seed v13 rows");
    drop(conn);

    let store = SqliteStore::open(&path).expect("upgrade");
    assert_eq!(
        schema_version(&store.conn).expect("version"),
        SCHEMA_VERSION
    );
    let loaded = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!(
        loaded.reads,
        [(
            "agent-1".to_string(),
            PathBuf::from("src/a.rs"),
            2,
            String::new()
        )]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_fresh_read_keeps_the_idle_buffer_that_it_names() {
    let path = temp_db_path("idle_read");
    let mut store = SqliteStore::open(&path).expect("open");
    let clean = PathBuf::from("src/clean.rs");
    let mut committed = Buffer::from_bytes(clean.clone(), b"alpha\n").expect("buffer");
    committed.version = 3;
    committed.base_version = 3;
    let mut delta = PersistDelta::default();
    delta.upsert_buffers.insert(clean.clone(), committed);
    store.apply_delta(&delta).expect("save");
    store
        .conn
        .execute_batch("UPDATE buffers SET at_ms = 0;")
        .expect("age the row");
    let mut read = PersistDelta::default();
    read.upsert_reads
        .insert(("agent-1".into(), clean), (3, String::new()));
    store.apply_delta(&read).expect("save read");
    let loaded = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!(loaded.buffers.len(), 1);
    assert_eq!(loaded.reads.len(), 1);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_idle_clean_buffer_and_its_reads_are_dropped_but_staged_edits_stay() {
    let path = temp_db_path("idle_rows");
    let mut store = SqliteStore::open(&path).expect("open");
    let clean = PathBuf::from("src/clean.rs");
    let staged = PathBuf::from("src/staged.rs");
    let mut committed = Buffer::from_bytes(clean.clone(), b"alpha\n").expect("buffer");
    committed.version = 3;
    committed.base_version = 3;
    let mut edited = Buffer::from_bytes(staged.clone(), b"alpha\n").expect("buffer");
    edited.lines[0] = "beta".into();
    edited.version = 3;
    let mut delta = PersistDelta::default();
    delta.upsert_buffers.insert(clean.clone(), committed);
    delta.upsert_buffers.insert(staged.clone(), edited);
    delta
        .upsert_reads
        .insert(("agent-1".into(), clean), (3, String::new()));
    delta
        .upsert_reads
        .insert(("agent-1".into(), staged.clone()), (3, String::new()));
    store.apply_delta(&delta).expect("save");
    store
        .conn
        .execute_batch("UPDATE buffers SET at_ms = 0; UPDATE reads SET at_ms = 0;")
        .expect("age the rows");

    let fresh = PathBuf::from("src/fresh.rs");
    let mut next = PersistDelta::default();
    next.upsert_buffers.insert(
        fresh.clone(),
        Buffer::from_bytes(fresh.clone(), b"gamma\n").expect("buffer"),
    );
    store.apply_delta(&next).expect("save fresh");

    let loaded = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot exists");
    let mut kept: Vec<PathBuf> = loaded
        .buffers
        .iter()
        .map(|buf| buf.rel_path.clone())
        .collect();
    kept.sort();
    assert_eq!(kept, [fresh, staged.clone()]);
    assert!(
        loaded.reads.is_empty(),
        "idle reads stayed: {:?}",
        loaded.reads
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_idle_read_without_a_buffer_is_dropped() {
    let path = temp_db_path("idle_reads");
    let mut store = SqliteStore::open(&path).expect("open");
    let mut delta = PersistDelta::default();
    delta.upsert_reads.insert(
        ("agent-1".into(), PathBuf::from("a.rs")),
        (1, String::new()),
    );
    store.apply_delta(&delta).expect("save");
    store
        .conn
        .execute_batch("UPDATE reads SET at_ms = 0;")
        .expect("age the read");

    let mut next = PersistDelta::default();
    next.upsert_reads.insert(
        ("agent-2".into(), PathBuf::from("b.rs")),
        (1, String::new()),
    );
    store.apply_delta(&next).expect("save fresh");

    let loaded = store
        .load_snapshot(LogDetail::Summary)
        .expect("load")
        .expect("snapshot exists");
    assert_eq!(
        loaded.reads,
        [(
            "agent-2".to_string(),
            PathBuf::from("b.rs"),
            1,
            String::new()
        )]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn open_skips_the_write_lock_when_the_schema_is_current() {
    use std::sync::mpsc;

    let path = temp_db_path("open_current_schema");
    drop(SqliteStore::open(&path).expect("create schema"));
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder_path = path.clone();
    let holder = thread::spawn(move || {
        let conn = Connection::open(&holder_path).expect("holder open");
        conn.execute_batch("BEGIN IMMEDIATE;")
            .expect("holder begin immediate");
        locked_tx.send(()).expect("signal lock acquired");
        release_rx.recv().expect("wait for release");
        conn.execute_batch("COMMIT;").expect("holder commit");
    });

    locked_rx.recv().expect("wait for lock");
    let started = Instant::now();
    let open_result = SqliteStore::open(&path);
    let waited = started.elapsed();
    release_tx.send(()).expect("release lock");
    holder.join().expect("holder thread");

    assert!(
        open_result.is_ok(),
        "open must not need the write lock: {:?}",
        open_result.err()
    );
    assert!(
        waited < Duration::from_secs(1),
        "open waited {waited:?} for the write lock"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn data_version_changes_only_after_another_connection_commits() {
    let path = temp_db_path("data_version");
    let store = SqliteStore::open(&path).expect("open");
    let before = store.data_version().expect("version");
    assert_eq!(store.data_version().expect("version again"), before);

    let other = Connection::open(&path).expect("other open");
    other
        .execute("UPDATE counters SET state_seq = 1", [])
        .expect("other write");
    assert_ne!(store.data_version().expect("version after commit"), before);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_tx_keeps_its_staged_time_and_gets_its_done_time_once() {
    let path = temp_db_path("tx_times");
    let mut store = SqliteStore::open(&path).expect("open");
    let mut snapshot = seeded_snapshot(2);
    store.save_snapshot(&snapshot).expect("save staged");
    let load = |store: &SqliteStore| {
        store
            .load_snapshot(LogDetail::Summary)
            .expect("load")
            .expect("snapshot exists")
            .tx_log
    };
    let staged = load(&store);
    assert!(
        staged
            .iter()
            .all(|tx| tx.staged_at_ms > 0 && tx.done_at_ms == 0)
    );

    snapshot.tx_log[0].status = TxStatus::Committed;
    snapshot.tx_log[1].status = TxStatus::Reverted;
    store.save_snapshot(&snapshot).expect("save done");
    let done = load(&store);
    for (before, after) in staged.iter().zip(&done) {
        assert_eq!(after.staged_at_ms, before.staged_at_ms);
        assert!(after.done_at_ms >= after.staged_at_ms);
    }

    std::thread::sleep(std::time::Duration::from_millis(5));
    store.save_snapshot(&snapshot).expect("save again");
    let again = load(&store);
    assert_eq!(
        again.iter().map(|tx| tx.done_at_ms).collect::<Vec<_>>(),
        done.iter().map(|tx| tx.done_at_ms).collect::<Vec<_>>()
    );
    let _ = std::fs::remove_file(&path);
}
