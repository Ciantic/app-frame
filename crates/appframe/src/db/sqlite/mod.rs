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

use crate::db::Db;
use crate::db::DbArguments;
use crate::db::DbRow;
use crate::db::TableMeta;
use crate::db::query::render::quoted;
pub use pool::SqliteDb;
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;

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
    identity: &[(&str, &str)],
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
        .map(|(name, _)| format!("{} = ?", quoted(name)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let sql = format!(
        "SELECT {columns} FROM {} WHERE {predicate}",
        quoted(meta.table)
    );
    let mut args = DbArguments::for_dialect(tx.dialect());
    bind(&mut args)?;
    tx.fetch_one_raw(sql, args).await
}
