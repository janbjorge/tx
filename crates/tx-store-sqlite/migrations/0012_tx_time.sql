-- The Unix time in milliseconds when the store saved a transaction as staged,
-- and when it saw the transaction committed or reverted. 0 means unknown, or
-- not done yet. Rows saved before this column existed keep 0.
ALTER TABLE tx_log ADD COLUMN staged_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tx_log ADD COLUMN done_at_ms INTEGER NOT NULL DEFAULT 0;
