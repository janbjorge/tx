-- A read also records the disk hash of the file it showed. A file with no
-- buffer row loads again as v1, and a read of other text must not name it.
-- An empty hash means that the read has none to compare.
ALTER TABLE reads ADD COLUMN disk_hash TEXT NOT NULL DEFAULT '';
