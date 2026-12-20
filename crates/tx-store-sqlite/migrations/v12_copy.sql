-- Copy the version 12 rows into the new tables, then drop the old ones.
UPDATE counters SET
    next_tx_id = COALESCE(
        (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'next_tx_id'), 1),
    state_seq = COALESCE(
        (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'state_seq'), 0);

INSERT INTO buffers (
    rel_path, disk_hash, base_version, version, trailing_newline, crlf, bom,
    base_lines_json, lines_json, history_json, at_ms
)
SELECT
    rel_path, disk_hash, base_version, version, trailing_newline, crlf, bom,
    base_lines_json,
    CASE WHEN lines_json = base_lines_json THEN NULL ELSE lines_json END,
    history_json, at_ms
FROM v12_buffers;

INSERT INTO reads (rel_path, actor, version, at_ms)
SELECT rel_path, actor, version, at_ms FROM v12_reads;

INSERT INTO txs (
    id, actor, intent, status, files_json, added, removed, script, diff,
    inverse_ops_json, staged_at_ms, done_at_ms
)
SELECT
    id, actor, intent, status, files_json, added, removed, script, diff,
    CASE WHEN status = 'staged' THEN inverse_ops_json ELSE '[]' END,
    staged_at_ms, done_at_ms
FROM v12_tx_log;

INSERT INTO events (seq, frame_json, at_ms)
SELECT seq, frame_json, at_ms FROM v12_events;

INSERT INTO client_sessions (session_id, state_json, updated_seq)
SELECT session_id, state_json, updated_seq FROM v12_client_sessions;

DROP TABLE v12_buffers;
DROP TABLE v12_reads;
DROP TABLE v12_tx_log;
DROP TABLE v12_events;
DROP TABLE v12_client_sessions;
DROP TABLE meta;
DROP TABLE recent_conflicts;
