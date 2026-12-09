use anyhow::{Context, Result};
use rusqlite::{Connection, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use tx_app::{InverseSplice, TxRecord, TxStatus, WorkspaceSnapshot};
use tx_domain::buffer::{Buffer, LineDelta};
use tx_domain::metrics::{MetricsTotals, MetricsTracker};

const MIGRATIONS: &[(u32, &str)] = &[(1, include_str!("../migrations/0001_init.sql"))];

pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db {}", path.display()))?;
        configure_connection(&conn)?;
        run_migrations(&conn)?;
        Ok(Self { conn })
    }

    pub fn load_snapshot(&self) -> Result<Option<WorkspaceSnapshot>> {
        let next_tx_id = load_next_tx_id(&self.conn)?;
        let Some(next_tx_id) = next_tx_id else {
            return Ok(None);
        };
        let buffers = load_buffers(&self.conn)?;
        let tx_log = load_tx_log(&self.conn)?;
        let metrics = load_metrics(&self.conn)?;
        Ok(Some(WorkspaceSnapshot {
            next_tx_id,
            buffers,
            tx_log,
            metrics,
        }))
    }

    pub fn save_snapshot(&mut self, snapshot: &WorkspaceSnapshot) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_meta(&tx, snapshot.next_tx_id)?;
        write_buffers(&tx, &snapshot.buffers)?;
        write_tx_log(&tx, &snapshot.tx_log)?;
        write_metrics(&tx, &snapshot.metrics)?;
        tx.commit()?;
        Ok(())
    }
}

fn configure_connection(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA mmap_size = 268435456;
         PRAGMA busy_timeout = 5000;",
    )
    .context("failed to configure sqlite pragmas")
}

fn run_migrations(conn: &Connection) -> Result<()> {
    let current_version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    for &(version, sql) in MIGRATIONS {
        if version <= current_version {
            continue;
        }
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let apply_result = (|| -> Result<()> {
            conn.execute_batch(sql)
                .with_context(|| format!("migration {version} failed"))?;
            conn.execute_batch(&format!("PRAGMA user_version = {version};"))?;
            conn.execute_batch("COMMIT;")?;
            Ok(())
        })();
        if let Err(err) = apply_result {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(err);
        }
    }
    Ok(())
}

fn load_next_tx_id(conn: &Connection) -> Result<Option<u64>> {
    let mut stmt = conn.prepare_cached("SELECT value FROM meta WHERE key = 'next_tx_id'")?;
    let mut rows = stmt.query([])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let raw: String = row.get(0)?;
    let parsed: u64 = raw.parse().context("invalid next_tx_id in sqlite meta")?;
    Ok(Some(parsed))
}

fn load_buffers(conn: &Connection) -> Result<Vec<Buffer>> {
    let mut stmt = conn.prepare_cached(
        "SELECT rel_path, disk_hash, version, trailing_newline, crlf,
                base_lines_json, lines_json, history_json
         FROM buffers",
    )?;
    let mut rows = stmt.query([])?;
    let mut buffers = Vec::new();
    while let Some(row) = rows.next()? {
        let rel_path: String = row.get(0)?;
        let disk_hash: String = row.get(1)?;
        let version_raw: i64 = row.get(2)?;
        let trailing_newline: i64 = row.get(3)?;
        let crlf: i64 = row.get(4)?;
        let base_lines_json: String = row.get(5)?;
        let lines_json: String = row.get(6)?;
        let history_json: String = row.get(7)?;
        let base_lines: Vec<String> = serde_json::from_str(&base_lines_json)?;
        let lines: Vec<String> = serde_json::from_str(&lines_json)?;
        let history: Vec<LineDelta> = serde_json::from_str(&history_json)?;
        buffers.push(Buffer {
            rel_path: PathBuf::from(rel_path),
            base_lines,
            lines,
            trailing_newline: trailing_newline != 0,
            crlf: crlf != 0,
            disk_hash,
            version: u64::try_from(version_raw).unwrap_or(1),
            history,
        });
    }
    Ok(buffers)
}

fn load_tx_log(conn: &Connection) -> Result<Vec<TxRecord>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, actor, intent, status, files_json, added, removed, diff, inverse_ops_json
         FROM tx_log
         ORDER BY id ASC",
    )?;
    let mut rows = stmt.query([])?;
    let mut records = Vec::new();
    while let Some(row) = rows.next()? {
        let id_raw: i64 = row.get(0)?;
        let actor: String = row.get(1)?;
        let intent: String = row.get(2)?;
        let status_raw: String = row.get(3)?;
        let files_json: String = row.get(4)?;
        let added_raw: i64 = row.get(5)?;
        let removed_raw: i64 = row.get(6)?;
        let diff: String = row.get(7)?;
        let inverse_ops_json: String = row.get(8)?;
        let status = match status_raw.as_str() {
            "committed" => TxStatus::Committed,
            "reverted" => TxStatus::Reverted,
            _ => TxStatus::Staged,
        };
        let files: Vec<PathBuf> = serde_json::from_str(&files_json)?;
        let inverse_ops: Vec<InverseSplice> = serde_json::from_str(&inverse_ops_json)?;
        records.push(TxRecord {
            id: u64::try_from(id_raw).unwrap_or(0),
            actor,
            intent,
            status,
            files,
            added: usize::try_from(added_raw).unwrap_or(0),
            removed: usize::try_from(removed_raw).unwrap_or(0),
            diff,
            inverse_ops,
        });
    }
    Ok(records)
}

fn load_metrics(conn: &Connection) -> Result<MetricsTracker> {
    let mut stmt =
        conn.prepare_cached("SELECT actor, totals_json, peeked_paths_json FROM metrics")?;
    let mut rows = stmt.query([])?;
    let mut by_actor: BTreeMap<String, MetricsTotals> = BTreeMap::new();
    let mut peeked_paths: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let actor: String = row.get(0)?;
        let totals_json: String = row.get(1)?;
        let peeked_json: String = row.get(2)?;
        let totals: MetricsTotals = serde_json::from_str(&totals_json)?;
        let paths: BTreeSet<String> = serde_json::from_str(&peeked_json)?;
        by_actor.insert(actor.clone(), totals);
        if !paths.is_empty() {
            peeked_paths.insert(actor, paths);
        }
    }
    Ok(MetricsTracker::from_parts(by_actor, peeked_paths))
}

fn write_meta(conn: &Connection, next_tx_id: u64) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )?;
    stmt.execute(params!["next_tx_id", next_tx_id.to_string()])?;
    Ok(())
}

fn write_buffers(conn: &Connection, buffers: &[Buffer]) -> Result<()> {
    conn.execute("DELETE FROM buffers", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO buffers (
            rel_path, disk_hash, version, trailing_newline, crlf,
            base_lines_json, lines_json, history_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for buf in buffers {
        let rel_path = buf.rel_path.to_string_lossy();
        let version = i64::try_from(buf.version).unwrap_or(i64::MAX);
        let trailing_newline = i64::from(buf.trailing_newline);
        let crlf = i64::from(buf.crlf);
        let base_lines_json = serde_json::to_string(&buf.base_lines)?;
        let lines_json = serde_json::to_string(&buf.lines)?;
        let history_json = serde_json::to_string(&buf.history)?;
        stmt.execute(params![
            rel_path,
            buf.disk_hash,
            version,
            trailing_newline,
            crlf,
            base_lines_json,
            lines_json,
            history_json,
        ])?;
    }
    Ok(())
}

fn write_tx_log(conn: &Connection, tx_log: &[TxRecord]) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO tx_log (
            id, actor, intent, status, files_json, added, removed, diff, inverse_ops_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET
            status = excluded.status,
            diff = excluded.diff,
            inverse_ops_json = excluded.inverse_ops_json",
    )?;
    for record in tx_log {
        let id = i64::try_from(record.id).unwrap_or(i64::MAX);
        let status = match record.status {
            TxStatus::Staged => "staged",
            TxStatus::Committed => "committed",
            TxStatus::Reverted => "reverted",
        };
        let files_json = serde_json::to_string(&record.files)?;
        let added = i64::try_from(record.added).unwrap_or(i64::MAX);
        let removed = i64::try_from(record.removed).unwrap_or(i64::MAX);
        let inverse_ops_json = serde_json::to_string(&record.inverse_ops)?;
        stmt.execute(params![
            id,
            record.actor,
            record.intent,
            status,
            files_json,
            added,
            removed,
            record.diff,
            inverse_ops_json,
        ])?;
    }
    Ok(())
}

fn write_metrics(conn: &Connection, metrics: &MetricsTracker) -> Result<()> {
    conn.execute("DELETE FROM metrics", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO metrics (actor, totals_json, peeked_paths_json)
         VALUES (?1, ?2, ?3)",
    )?;
    let empty_paths: BTreeSet<String> = BTreeSet::new();
    for (actor, totals) in metrics.by_actor() {
        let paths = metrics.peeked_paths().get(actor).unwrap_or(&empty_paths);
        let totals_json = serde_json::to_string(totals)?;
        let peeked_json = serde_json::to_string(paths)?;
        stmt.execute(params![actor, totals_json, peeked_json])?;
    }
    Ok(())
}

enum WriterMsg {
    Save(WorkspaceSnapshot),
    Flush(mpsc::SyncSender<()>),
}

/// Asynchronous coalescing writer that batches queued snapshots into single
/// SQLite transactions off the request hot path.
pub struct StorageWriter {
    sender: Option<Sender<WriterMsg>>,
    handle: Option<JoinHandle<()>>,
}

impl StorageWriter {
    pub fn spawn(mut store: SqliteStore) -> Self {
        let (sender, receiver): (Sender<WriterMsg>, Receiver<WriterMsg>) = mpsc::channel();
        let handle = thread::spawn(move || {
            while let Ok(msg) = receiver.recv() {
                let mut latest: Option<WorkspaceSnapshot> = None;
                let mut waiters: Vec<mpsc::SyncSender<()>> = Vec::new();
                match msg {
                    WriterMsg::Save(snapshot) => latest = Some(snapshot),
                    WriterMsg::Flush(ack) => waiters.push(ack),
                }
                while let Ok(next_msg) = receiver.try_recv() {
                    match next_msg {
                        WriterMsg::Save(snapshot) => latest = Some(snapshot),
                        WriterMsg::Flush(ack) => waiters.push(ack),
                    }
                }
                if let Some(snapshot) = latest {
                    let _ = store.save_snapshot(&snapshot);
                }
                for ack in waiters {
                    let _ = ack.send(());
                }
            }
        });
        Self {
            sender: Some(sender),
            handle: Some(handle),
        }
    }

    pub fn enqueue(&self, snapshot: WorkspaceSnapshot) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(WriterMsg::Save(snapshot));
        }
    }

    pub fn flush(&self) {
        let Some(sender) = &self.sender else {
            return;
        };
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if sender.send(WriterMsg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv();
        }
    }

    pub fn finish(&mut self) {
        self.sender.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for StorageWriter {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_db_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        std::env::temp_dir().join(format!("tx_storage_{label}_{nanos}.db"))
    }

    #[test]
    fn migrations_are_idempotent_and_set_user_version() {
        let path = temp_db_path("migrate");
        let store = SqliteStore::open(&path).expect("open first");
        let version: u32 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("query version");
        assert_eq!(version, 1);
        drop(store);

        let reopened = SqliteStore::open(&path).expect("open second");
        let version_after: u32 = reopened
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("query version");
        assert_eq!(version_after, 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn snapshot_roundtrip_preserves_buffers_log_and_metrics() {
        let path = temp_db_path("roundtrip");
        let mut store = SqliteStore::open(&path).expect("open");
        assert!(store.load_snapshot().expect("empty load").is_none());

        let mut buf =
            Buffer::from_bytes(PathBuf::from("src/lib.rs"), b"alpha\nbeta\n").expect("buf");
        buf.lines[0] = "ALPHA".into();
        buf.version = 2;

        let mut metrics = MetricsTracker::default();
        metrics.record_peek("agent-1", "src/lib.rs", 200, 40);
        metrics.record_edit("agent-1", 10, 20);

        let snapshot = WorkspaceSnapshot {
            next_tx_id: 2,
            buffers: vec![buf],
            tx_log: vec![TxRecord {
                id: 1,
                actor: "agent-1".into(),
                intent: "uppercase alpha".into(),
                status: TxStatus::Staged,
                files: vec![PathBuf::from("src/lib.rs")],
                added: 1,
                removed: 1,
                diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n".into(),
                inverse_ops: vec![InverseSplice {
                    path: PathBuf::from("src/lib.rs"),
                    start: 1,
                    inserted_len: 1,
                    removed_lines: vec!["alpha".into()],
                }],
            }],
            metrics,
        };

        store.save_snapshot(&snapshot).expect("save");
        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");

        assert_eq!(loaded.next_tx_id, 2);
        assert_eq!(loaded.buffers.len(), 1);
        assert_eq!(loaded.buffers[0].lines, vec!["ALPHA", "beta"]);
        assert_eq!(loaded.tx_log.len(), 1);
        assert_eq!(loaded.tx_log[0].actor, "agent-1");
        assert_eq!(loaded.metrics.summary(None).totals.peeks, 1);
        assert_eq!(loaded.metrics.summary(None).totals.edits, 1);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn writer_coalesces_queued_snapshots_and_flushes_on_finish() {
        let path = temp_db_path("writer");
        let store = SqliteStore::open(&path).expect("open");
        let mut writer = StorageWriter::spawn(store);

        for next_id in 2..=20 {
            writer.enqueue(WorkspaceSnapshot {
                next_tx_id: next_id,
                buffers: Vec::new(),
                tx_log: Vec::new(),
                metrics: MetricsTracker::default(),
            });
        }
        writer.finish();

        let reopened = SqliteStore::open(&path).expect("reopen");
        let loaded = reopened
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 20);
        let _ = std::fs::remove_file(&path);
    }
}
