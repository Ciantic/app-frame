use crate::db::DbArguments;
use crate::db::QueryDialect;
use crate::db::TableMeta;

pub fn default_dialect() -> impl SqlDialect + QueryDialect {
    #[cfg(feature = "postgres")]
    {
        crate::db::Postgres
    }
    #[cfg(all(not(feature = "postgres"), feature = "sqlite"))]
    {
        crate::db::Sqlite
    }
}

/// A database handle or a standalone SQL dialect.
pub trait HasDialect {
    type Dialect: SqlDialect + ?Sized;
    fn dialect(&self) -> &Self::Dialect;
}

impl<D: SqlDialect + ?Sized> HasDialect for D {
    type Dialect = Self;

    fn dialect(&self) -> &Self {
        self
    }
}

pub trait SqlDialect: std::fmt::Debug + Send + Sync {
    fn name(&self) -> &'static str;
    fn arguments(&self) -> DbArguments;
    fn sql(&self, pair: DialectSql) -> &'static str;
    fn placeholder(&self, index: usize) -> String;

    /// Comparison following a column for a list bound with `DbCodec::bind_list_refs` at a one-based index.
    fn list_predicate(&self, index: usize, count: usize) -> String;

    #[doc(hidden)]
    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialectSql {
    pub postgres: &'static str,
    pub sqlite: &'static str,
}
