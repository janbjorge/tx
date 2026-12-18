-- The Unix time in milliseconds when the store saved the event; 0 for
-- events saved before this column existed.
ALTER TABLE events ADD COLUMN at_ms INTEGER NOT NULL DEFAULT 0;
