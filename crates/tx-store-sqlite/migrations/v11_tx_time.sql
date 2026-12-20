-- tx 0.10 saved version 11, which has no tx times. 0 means unknown.
ALTER TABLE tx_log ADD COLUMN staged_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tx_log ADD COLUMN done_at_ms INTEGER NOT NULL DEFAULT 0;
