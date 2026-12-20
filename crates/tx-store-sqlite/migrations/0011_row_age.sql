-- The Unix time in milliseconds when a request last saved the row. A clean
-- buffer and a read that stay idle for a long time are dropped. Rows that
-- exist now count as saved at the time of this migration.
ALTER TABLE buffers ADD COLUMN at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE reads ADD COLUMN at_ms INTEGER NOT NULL DEFAULT 0;
UPDATE buffers SET at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000;
UPDATE reads SET at_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000;
CREATE INDEX IF NOT EXISTS buffers_at_ms ON buffers (at_ms);
CREATE INDEX IF NOT EXISTS reads_at_ms ON reads (at_ms);
