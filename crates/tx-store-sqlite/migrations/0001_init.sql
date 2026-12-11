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
