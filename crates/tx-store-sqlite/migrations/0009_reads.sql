CREATE TABLE IF NOT EXISTS reads (
    actor TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    version INTEGER NOT NULL,
    PRIMARY KEY (actor, rel_path)
);
