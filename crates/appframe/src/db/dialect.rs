use crate::db::Assignment;
use crate::db::DbArguments;
use crate::db::ErasedColumn;
use crate::db::InsertError;
use crate::db::Meta;
use crate::db::PlannedChildSql;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::RenderedInsert;
use crate::db::TableMeta;
use crate::db::query;

pub fn default_dialect() -> impl SqlDialect {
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
    fn render_insert(
        &self,
        meta: &TableMeta,
        assignments: Vec<Assignment<'_>>,
    ) -> Result<RenderedInsert, InsertError>;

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
