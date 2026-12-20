-- Move the version 12 tables aside, so that schema.sql can create the
-- new ones. The indexes go with their tables, so drop them by name.
DROP INDEX buffers_at_ms;
DROP INDEX reads_at_ms;
ALTER TABLE buffers RENAME TO v12_buffers;
ALTER TABLE reads RENAME TO v12_reads;
ALTER TABLE tx_log RENAME TO v12_tx_log;
ALTER TABLE events RENAME TO v12_events;
ALTER TABLE client_sessions RENAME TO v12_client_sessions;
