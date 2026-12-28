CREATE TABLE todo_list (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE todo (
    id INTEGER PRIMARY KEY,
    list_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    done INTEGER NOT NULL DEFAULT 0 CHECK (done IN (0, 1)),
    notes TEXT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    version INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (list_id) REFERENCES todo_list (id) ON DELETE CASCADE
) STRICT;

CREATE VIEW open_todos AS
SELECT list_id, COUNT(*) AS remaining
FROM todo
WHERE done = 0
GROUP BY list_id;

-- @model(query, insert, delete)
-- @backend(sqlite)
CREATE TABLE sync_queue (
    todo_id INTEGER PRIMARY KEY REFERENCES todo (id),
    -- @newtype(SyncAttempts)
    attempts INTEGER NOT NULL DEFAULT 0
) STRICT;
