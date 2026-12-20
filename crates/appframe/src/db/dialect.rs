/// Active SQL backend dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    #[cfg(feature = "postgres")]
    Postgres,
    #[cfg(feature = "sqlite")]
    Sqlite,
}

impl Dialect {
    /// Returns the default compiled dialect (PostgreSQL when enabled, otherwise SQLite).
    pub const fn default_compiled() -> Self {
        #[cfg(feature = "postgres")]
        {
            return Dialect::Postgres;
        }
        #[cfg(all(not(feature = "postgres"), feature = "sqlite"))]
        {
            return Dialect::Sqlite;
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => "postgres",
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => "sqlite",
        }
    }

    pub const fn is_postgres(self) -> bool {
        #[cfg(feature = "postgres")]
        if matches!(self, Dialect::Postgres) {
            return true;
        }
        false
    }

    pub const fn is_sqlite(self) -> bool {
        #[cfg(feature = "sqlite")]
        if matches!(self, Dialect::Sqlite) {
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialectSql {
    pub postgres: &'static str,
    pub sqlite: &'static str,
}

impl DialectSql {
    pub const fn for_dialect(self, dialect: Dialect) -> &'static str {
        match dialect {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => self.postgres,
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => self.sqlite,
        }
    }
}

/// Canonical UTC RFC3339 format used for SQLite `TEXT` timestamps so lexical order matches time.
pub const SQLITE_TIMESTAMP_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.6fZ";

/// SQLite default expression producing the exact format of [`SQLITE_TIMESTAMP_FORMAT`].
pub const SQLITE_NOW_EXPR: &str = "(strftime('%Y-%m-%dT%H:%M:%f000Z', 'now'))";

/// Built-in SQLite RFC 9562 lowercase hyphenated UUIDv7 expression.
pub const SQLITE_UUIDV7_EXPR: &str =
    "(lower(printf('%08x-%04x-7%s-%s%s-%s', CAST(unixepoch('subsec') * 1000 AS INTEGER) >> 16, \
     CAST(unixepoch('subsec') * 1000 AS INTEGER) & 65535, substr(hex(randomblob(2)), 2, 3), \
     substr('89ab', abs(random() % 4) + 1, 1), substr(hex(randomblob(2)), 2, 3), \
     hex(randomblob(6)))))";
