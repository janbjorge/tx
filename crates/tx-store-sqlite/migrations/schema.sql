-- The state schema, version 15. Times are Unix milliseconds.

-- The ids that tx hands out. They only grow, so no id comes back after
-- its rows are pruned.
CREATE TABLE counters (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    next_tx_id INTEGER NOT NULL,
    state_seq INTEGER NOT NULL
);
INSERT INTO counters (id, next_tx_id, state_seq) VALUES (1, 1, 0);

-- One row per open file. lines_json is NULL when the lines equal the base
-- lines. at_ms is when a request last saved the row; an idle clean row is
-- dropped. deleted is 1 when the next commit removes the file. mode holds
-- the permission bits that a staged rename brings to this path.
CREATE TABLE buffers (
    rel_path TEXT PRIMARY KEY,
    disk_hash TEXT NOT NULL,
    base_version INTEGER NOT NULL,
    version INTEGER NOT NULL,
    trailing_newline INTEGER NOT NULL,
    crlf INTEGER NOT NULL,
    bom INTEGER NOT NULL,
    base_lines_json TEXT NOT NULL,
    lines_json TEXT,
    history_json TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    mode INTEGER
);
CREATE INDEX buffers_at_ms ON buffers (at_ms);

-- The version of each file that each actor last read, and the disk hash
-- of the text it showed. An empty hash means that the read has none to
-- compare. The key starts with the path, as each request looks reads up
-- by path.
CREATE TABLE reads (
    rel_path TEXT NOT NULL,
    actor TEXT NOT NULL,
    version INTEGER NOT NULL,
    disk_hash TEXT NOT NULL DEFAULT '',
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (rel_path, actor)
);
CREATE INDEX reads_at_ms ON reads (at_ms);

-- One row per transaction. Only a staged transaction keeps its inverse
-- ops, as undo takes only a staged one. done_at_ms is 0 while staged, and
-- a time of 0 means unknown.
CREATE TABLE txs (
    id INTEGER PRIMARY KEY,
    actor TEXT NOT NULL,
    intent TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('staged', 'committed', 'reverted')),
    files_json TEXT NOT NULL,
    added INTEGER NOT NULL,
    removed INTEGER NOT NULL,
    script TEXT NOT NULL,
    diff TEXT NOT NULL,
    inverse_ops_json TEXT NOT NULL,
    staged_at_ms INTEGER NOT NULL,
    done_at_ms INTEGER NOT NULL
);

-- The newest events, for readers that poll.
CREATE TABLE events (
    seq INTEGER PRIMARY KEY,
    frame_json TEXT NOT NULL,
    at_ms INTEGER NOT NULL
);

-- Opaque client state per session key; updated_seq orders by recency.
CREATE TABLE client_sessions (
    session_id TEXT PRIMARY KEY,
    state_json TEXT NOT NULL,
    updated_seq INTEGER NOT NULL
);
