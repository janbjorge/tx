-- The version 12 schema: migrations 0001 to 0012 in order. The upgrade
-- test builds a version 12 database from it.

-- 0001_init.sql
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS buffers (
    rel_path TEXT PRIMARY KEY,
    disk_hash TEXT NOT NULL,
    version INTEGER NOT NULL,
    trailing_newline INTEGER NOT NULL,
    crlf INTEGER NOT NULL,
    base_lines_json TEXT NOT NULL,
    lines_json TEXT NOT NULL,
    history_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tx_log (
    id INTEGER PRIMARY KEY,
    actor TEXT NOT NULL,
    intent TEXT NOT NULL,
    status TEXT NOT NULL,
    files_json TEXT NOT NULL,
    added INTEGER NOT NULL,
    removed INTEGER NOT NULL,
    diff TEXT NOT NULL,
    inverse_ops_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS metrics (
    actor TEXT PRIMARY KEY,
    totals_json TEXT NOT NULL,
    peeked_paths_json TEXT NOT NULL
);
-- 0002_sessions.sql
CREATE TABLE IF NOT EXISTS recent_conflicts (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    actor TEXT NOT NULL,
    path TEXT NOT NULL,
    reason TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS client_sessions (
    session_id TEXT PRIMARY KEY,
    state_json TEXT NOT NULL
);
-- 0003_session_recency.sql
ALTER TABLE client_sessions ADD COLUMN updated_seq INTEGER NOT NULL DEFAULT 0;
-- 0004_buffer_base_version.sql
ALTER TABLE buffers ADD COLUMN base_version INTEGER NOT NULL DEFAULT 1;
-- 0005_tx_script.sql
ALTER TABLE tx_log ADD COLUMN script TEXT NOT NULL DEFAULT '';
-- 0006_buffer_bom.sql
ALTER TABLE buffers ADD COLUMN bom INTEGER NOT NULL DEFAULT 0;
-- 0007_drop_metrics.sql
DROP TABLE IF EXISTS metrics;
-- 0008_events.sql
CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY,
    frame_json TEXT NOT NULL
);
-- 0009_reads.sql
CREATE TABLE IF NOT EXISTS reads (
    actor TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    version INTEGER NOT NULL,
    PRIMARY KEY (actor, rel_path)
);
-- 0010_event_time.sql
-- The Unix time in milliseconds when the store saved the event; 0 for
-- events saved before this column existed.
ALTER TABLE events ADD COLUMN at_ms INTEGER NOT NULL DEFAULT 0;
-- 0011_row_age.sql
-- The Unix time in milliseconds when a request last saved the row. A clean
-- buffer and a read that stay idle for a long time are dropped. Rows that
-- exist now count as saved at the time of this migration.
ALTER TABLE buffers ADD COLUMN at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE reads ADD COLUMN at_ms INTEGER NOT NULL DEFAULT 0;
UPDATE buffers SET at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000;
UPDATE reads SET at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000;
CREATE INDEX IF NOT EXISTS buffers_at_ms ON buffers (at_ms);
CREATE INDEX IF NOT EXISTS reads_at_ms ON reads (at_ms);
-- 0012_tx_time.sql
-- The Unix time in milliseconds when the store saved a transaction as staged,
-- and when it saw the transaction committed or reverted. 0 means unknown, or
-- not done yet. Rows saved before this column existed keep 0.
ALTER TABLE tx_log ADD COLUMN staged_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tx_log ADD COLUMN done_at_ms INTEGER NOT NULL DEFAULT 0;