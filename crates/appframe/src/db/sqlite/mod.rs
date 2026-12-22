pub(crate) mod codec;
pub mod ddl;
pub(crate) mod delete;
pub(crate) mod insert;
pub(crate) mod merge;
pub(crate) mod patch;
pub(crate) mod plan;
mod pool;
pub(crate) mod render;
pub mod schema;

use self::render::quoted;
use crate::db::Db;
use crate::db::DbArguments;
use crate::db::DbRow;
use crate::db::DeleteDialect;
use crate::db::DeleteError;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
use crate::db::DialectSql;
use crate::db::ErasedColumn;
use crate::db::InsertDialect;
use crate::db::InsertError;
use crate::db::InsertLimits;
use crate::db::InsertRow;
use crate::db::MergeDialect;
use crate::db::MergeError;
use crate::db::MergeLimits;
use crate::db::MergeRow;
use crate::db::MergeStep;
use crate::db::Meta;
use crate::db::PatchDialect;
use crate::db::PatchError;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::PlannedChildSql;
use crate::db::QueryDialect;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::RenderedDelete;
use crate::db::RenderedInsert;
use crate::db::RenderedPatch;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::query;
pub use pool::SqliteDb;
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;

/// Canonical UTC RFC3339 format used for SQLite `TEXT` timestamps so lexical order matches time.
pub const SQLITE_TIMESTAMP_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.6fZ";

/// SQLite SQL dialect marker implementing [`SqlDialect`] and batch mutation dialect traits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Sqlite;

impl SqlDialect for Sqlite {
    fn name(&self) -> &'static str {
        "sqlite"
    }

    fn arguments(&self) -> DbArguments {
        DbArguments::Sqlite(Default::default())
    }

    fn sql(&self, pair: DialectSql) -> &'static str {
        pair.sqlite
    }

    fn list_predicate(&self, _index: usize, count: usize) -> String {
        format!("IN ({})", vec!["?"; count].join(", "))
    }

    fn placeholder(&self, _index: usize) -> String {
        "?".to_owned()
    }

    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>> {
        ddl::generate_body(owned, known)
    }
}

impl QueryDialect for Sqlite {
    fn render_select(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        raw: &RawQuery,
        limits: &QueryLimits,
        extra_select: &[&str],
        apply_default_limit: bool,
    ) -> Result<Rendered, query::Error> {
        render::render_select(
            meta,
            columns,
            raw,
            limits,
            extra_select,
            apply_default_limit,
        )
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
        plan::render_child_batch_plan(
            meta,
            columns,
            local_and_target_cols,
            child_query,
            is_many,
            extra_select,
            limits,
        )
    }
}

impl<P: InsertRow> InsertDialect<P> for Sqlite
where
    P::Model: crate::db::Table<crate::db::Sqlite>,
{
    type Output = Vec<RenderedInsert>;

    fn render_insert(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: InsertLimits,
    ) -> Result<Self::Output, InsertError> {
        insert::plan(entries, returning, limits)
    }
}

impl<P: PatchRow> PatchDialect<P> for Sqlite
where
    P::Model: crate::db::Table<crate::db::Sqlite>,
{
    type Output = Vec<RenderedPatch>;

    fn render_patch(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: PatchLimits,
    ) -> Result<Self::Output, PatchError> {
        patch::plan(entries, returning, limits)
    }
}

impl<P: MergeRow> MergeDialect<P> for Sqlite
where
    P::Model: crate::db::Table<crate::db::Sqlite>,
{
    type Output = Vec<MergeStep>;

    fn render_merge(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: MergeLimits,
    ) -> Result<Self::Output, MergeError> {
        merge::plan(entries, returning, limits)
    }
}

impl<K: DeleteKey> DeleteDialect<K> for Sqlite
where
    K::Model: crate::db::Table<crate::db::Sqlite>,
{
    type Output = Vec<RenderedDelete>;

    fn render_delete(
        &self,
        entries: &[K],
        returning: &[&str],
        limits: DeleteLimits,
    ) -> Result<Self::Output, DeleteError> {
        delete::plan(entries, returning, limits)
    }
}

/// Registers exact decimal comparisons on every connection created from these options.
pub fn configure(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options.collation("appframe_decimal", |left, right| {
        match (
            Decimal::from_str_exact(left),
            Decimal::from_str_exact(right),
        ) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            (Err(_), Err(_)) => left.cmp(right),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        }
    })
}

pub(crate) fn is_sqlite_decimal(sqlite_type: &str) -> bool {
    sqlite_type.trim().eq_ignore_ascii_case("decimal_text")
}

// SQLite RETURNING observes the row before AFTER triggers run.
async fn after_triggers(
    tx: &SqliteDb,
    meta: &TableMeta,
    identity: &[&str],
    returning: &[&str],
    row: DbRow,
    bind: impl FnOnce(&mut DbArguments) -> sqlx::Result<()>,
) -> sqlx::Result<DbRow> {
    if meta.sqlite_trigger_definitions.is_empty() || returning == meta.primary_key {
        return Ok(row);
    }
    let columns = returning
        .iter()
        .map(|name| quoted(name))
        .collect::<Vec<_>>()
        .join(", ");
    let predicate = identity
        .iter()
        .map(|name| format!("{} = ?", quoted(name)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let sql = format!(
        "SELECT {columns} FROM {} WHERE {predicate}",
        quoted(meta.table)
    );
    let mut args = Sqlite.arguments();
    bind(&mut args)?;
    tx.fetch_one_raw(sql, args).await
}
