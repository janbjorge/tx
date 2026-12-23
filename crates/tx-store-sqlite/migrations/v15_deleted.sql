-- A buffer also records that the next commit removes its file. An empty
-- list of lines is an empty file, so it cannot say that.
ALTER TABLE buffers ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0;
