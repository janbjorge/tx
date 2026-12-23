-- A buffer also records that the next commit removes its file. An empty
-- list of lines is an empty file, so it cannot say that. A staged rename
-- keeps the mode of the old file at the new path.
ALTER TABLE buffers ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0;
ALTER TABLE buffers ADD COLUMN mode INTEGER;
