use crate::db::ErasedColumn;
use crate::db::InsertError;
use crate::db::InsertRow;
use crate::db::Meta;
use crate::db::PlannedChildSql;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::RenderedInsert;
use crate::db::TableMeta;
use crate::db::query;

/// Active SQL backend dialect tag.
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

/// SQL rendering and DDL generation contract implemented by each dialect and [`crate::db::Db`] handle.
pub trait SqlDialect {
    /// Returns the runtime [`Dialect`] tag for this backend.
    fn dialect(&self) -> Dialect;

    #[doc(hidden)]
    fn render_select(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        raw: &RawQuery,
        limits: &QueryLimits,
        extra_select: &[&str],
        apply_default_limit: bool,
    ) -> Result<Rendered, query::Error>;

    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    fn render_child_batch_plan(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        local_and_target_cols: (&[&str], &[&str]),
        child_query: &RawQuery,
        is_many: bool,
        extra_select: &[&str],
        limits: &QueryLimits,
    ) -> Result<PlannedChildSql, query::Error>;

    #[doc(hidden)]
    fn render_insert<P: InsertRow>(
        &self,
        meta: &TableMeta,
        entries: &[P],
    ) -> Result<Vec<RenderedInsert>, InsertError>;

    #[doc(hidden)]
    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>>;
}

impl SqlDialect for Dialect {
    fn dialect(&self) -> Dialect {
        *self
    }

    fn render_select(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        raw: &RawQuery,
        limits: &QueryLimits,
        extra_select: &[&str],
        apply_default_limit: bool,
    ) -> Result<Rendered, query::Error> {
        match self {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => crate::db::Postgres.render_select(
                meta,
                columns,
                raw,
                limits,
                extra_select,
                apply_default_limit,
            ),
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => crate::db::Sqlite.render_select(
                meta,
                columns,
                raw,
                limits,
                extra_select,
                apply_default_limit,
            ),
        }
    }

    fn render_child_batch_plan(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        local_and_target_cols: (&[&str], &[&str]),
        child_query: &RawQuery,
        is_many: bool,
        extra_select: &[&str],
        limits: &QueryLimits,
    ) -> Result<PlannedChildSql, query::Error> {
        match self {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => crate::db::Postgres.render_child_batch_plan(
                meta,
                columns,
                local_and_target_cols,
                child_query,
                is_many,
                extra_select,
                limits,
            ),
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => crate::db::Sqlite.render_child_batch_plan(
                meta,
                columns,
                local_and_target_cols,
                child_query,
                is_many,
                extra_select,
                limits,
            ),
        }
    }

    fn render_insert<P: InsertRow>(
        &self,
        meta: &TableMeta,
        entries: &[P],
    ) -> Result<Vec<RenderedInsert>, InsertError> {
        match self {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => crate::db::Postgres.render_insert(meta, entries),
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => crate::db::Sqlite.render_insert(meta, entries),
        }
    }

    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>> {
        match self {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => crate::db::Postgres.generate_ddl_body(owned, known),
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => crate::db::Sqlite.generate_ddl_body(owned, known),
        }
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

/// SQLite default expression producing UTC RFC3339 microsecond timestamps so lexical order matches time.
pub const SQLITE_NOW_EXPR: &str = "(strftime('%Y-%m-%dT%H:%M:%f000Z', 'now'))";

/// Built-in SQLite RFC 9562 lowercase hyphenated UUIDv7 expression.
pub const SQLITE_UUIDV7_EXPR: &str =
    "(lower(printf('%08x-%04x-7%s-%s%s-%s', CAST(unixepoch('subsec') * 1000 AS INTEGER) >> 16, \
     CAST(unixepoch('subsec') * 1000 AS INTEGER) & 65535, substr(hex(randomblob(2)), 2, 3), \
     substr('89ab', abs(random() % 4) + 1, 1), substr(hex(randomblob(2)), 2, 3), \
     hex(randomblob(6)))))";
