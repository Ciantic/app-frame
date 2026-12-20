/// SQLite default expression producing UTC RFC3339 microsecond timestamps so lexical order matches time.
pub const SQLITE_NOW_EXPR: &str = "(strftime('%Y-%m-%dT%H:%M:%f000Z', 'now'))";

/// Built-in SQLite RFC 9562 lowercase hyphenated UUIDv7 expression.
pub const SQLITE_UUIDV7_EXPR: &str =
    "(lower(printf('%08x-%04x-7%s-%s%s-%s', CAST(unixepoch('subsec') * 1000 AS INTEGER) >> 16, \
     CAST(unixepoch('subsec') * 1000 AS INTEGER) & 65535, substr(hex(randomblob(2)), 2, 3), \
     substr('89ab', abs(random() % 4) + 1, 1), substr(hex(randomblob(2)), 2, 3), \
     hex(randomblob(6)))))";
