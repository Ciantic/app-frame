-- @model(query, insert)
CREATE TABLE todo_list (
    -- @newtype(ListId)
    -- @query_ops(eq, any)
    id BIGINT PRIMARY KEY,

    name TEXT NOT NULL UNIQUE
);

-- @model(query, insert, patch, merge, delete)
CREATE TABLE todo (
    -- @newtype(TodoId)
    -- @query_ops(eq, any)
    id BIGINT PRIMARY KEY,

    -- @query_ops(eq, any)
    list_id BIGINT NOT NULL,

    -- @orderable
    -- @query_ops(eq, like)
    -- @rust_name(task)
    title TEXT NOT NULL,

    -- @query_ops(eq)
    done BOOLEAN NOT NULL DEFAULT false,

    notes TEXT,

    -- @readonly
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    -- @version
    version BIGINT NOT NULL DEFAULT 0,

    -- @relation(list)
    -- @inverse(todos, many)
    FOREIGN KEY (list_id) REFERENCES todo_list (id) ON DELETE CASCADE
);

-- @model(query)
-- @tiebreaker(list_id)
CREATE VIEW open_todos AS
SELECT
    -- @query_ops(eq)
    list_id,

    -- @type(i64)
    -- @not_null
    -- @orderable
    COUNT(*) AS remaining
FROM todo
WHERE NOT done
GROUP BY list_id;

-- @model(query, insert)
-- @backend(postgres)
CREATE TABLE completion_log (
    todo_id BIGINT PRIMARY KEY REFERENCES todo (id),
    completed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
