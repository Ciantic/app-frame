use crate::db::Db;
use crate::db::DeleteError;
use crate::db::DeleteExecutor;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
use crate::db::DialectSql;
use crate::db::ErasedColumn;
use crate::db::FromDbRow;
use crate::db::HasDialect;
use crate::db::InsertError;
use crate::db::InsertExecutor;
use crate::db::InsertLimits;
use crate::db::InsertRow;
use crate::db::JoinKeyVal;
use crate::db::MergeError;
use crate::db::MergeExecutor;
use crate::db::MergeLimits;
use crate::db::MergeOutcome;
use crate::db::MergeRow;
use crate::db::Meta;
use crate::db::PatchError;
use crate::db::PatchExecutor;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::PlannedChildSql;
use crate::db::QueryDialect;
use crate::db::QueryExecutor;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use crate::db::pool::sealed;
#[cfg(feature = "postgres")]
use crate::db::postgres::PgDb;
#[cfg(feature = "postgres")]
use crate::db::postgres::Postgres;
use crate::db::query;
#[cfg(feature = "sqlite")]
use crate::db::sqlite::Sqlite;
#[cfg(feature = "sqlite")]
use crate::db::sqlite::SqliteDb;
#[cfg(feature = "postgres")]
use sqlx::PgPool;
#[cfg(feature = "sqlite")]
use sqlx::SqlitePool;
use std::future::Future;

/// Runtime-selected database handle wrapping any compiled backend.
#[derive(Clone, Debug)]
pub enum AnyDb {
    #[cfg(feature = "postgres")]
    Pg(PgDb),
    #[cfg(feature = "sqlite")]
    Sqlite(SqliteDb),
}

impl AnyDb {
    /// Connects to `url`, selecting the backend by URL scheme (`postgres://`, `postgresql://`, or `sqlite:`).
    pub async fn connect(url: &str) -> Result<Self, sqlx::Error> {
        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            #[cfg(feature = "postgres")]
            {
                return Ok(Self::Pg(PgDb::connect(url).await?));
            }
            #[cfg(not(feature = "postgres"))]
            {
                return Err(sqlx::Error::Configuration(
                    "appframe was compiled without the `postgres` feature".into(),
                ));
            }
        }
        if url.starts_with("sqlite:") {
            #[cfg(feature = "sqlite")]
            {
                return Ok(Self::Sqlite(SqliteDb::connect(url).await?));
            }
            #[cfg(not(feature = "sqlite"))]
            {
                return Err(sqlx::Error::Configuration(
                    "appframe was compiled without the `sqlite` feature".into(),
                ));
            }
        }
        Err(sqlx::Error::Configuration(
            format!("unsupported database URL scheme: {url}").into(),
        ))
    }

    #[cfg(feature = "postgres")]
    pub fn as_pg(&self) -> Option<&PgDb> {
        match self {
            AnyDb::Pg(db) => Some(db),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(_) => None,
        }
    }

    #[cfg(feature = "sqlite")]
    pub fn as_sqlite(&self) -> Option<&SqliteDb> {
        match self {
            AnyDb::Sqlite(db) => Some(db),
            #[cfg(feature = "postgres")]
            AnyDb::Pg(_) => None,
        }
    }
}

#[cfg(feature = "postgres")]
impl From<PgDb> for AnyDb {
    fn from(db: PgDb) -> Self {
        AnyDb::Pg(db)
    }
}

#[cfg(feature = "postgres")]
impl From<PgPool> for AnyDb {
    fn from(pool: PgPool) -> Self {
        AnyDb::Pg(PgDb::from_pool(pool))
    }
}

#[cfg(feature = "sqlite")]
impl From<SqliteDb> for AnyDb {
    fn from(db: SqliteDb) -> Self {
        AnyDb::Sqlite(db)
    }
}

#[cfg(feature = "sqlite")]
impl From<SqlitePool> for AnyDb {
    fn from(pool: SqlitePool) -> Self {
        AnyDb::Sqlite(SqliteDb::from_pool(pool))
    }
}

/// Runtime-selected SQL dialect wrapping any compiled backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnyDialect {
    #[cfg(feature = "postgres")]
    Pg(Postgres),
    #[cfg(feature = "sqlite")]
    Sqlite(Sqlite),
}

#[cfg(feature = "postgres")]
const ANY_PG_DIALECT: AnyDialect = AnyDialect::Pg(Postgres);
#[cfg(feature = "sqlite")]
const ANY_SQLITE_DIALECT: AnyDialect = AnyDialect::Sqlite(Sqlite);

impl SqlDialect for AnyDialect {
    fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "postgres")]
            AnyDialect::Pg(d) => d.name(),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.name(),
        }
    }

    fn arguments(&self) -> DbArguments {
        match self {
            #[cfg(feature = "postgres")]
            AnyDialect::Pg(d) => d.arguments(),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.arguments(),
        }
    }

    fn sql(&self, pair: DialectSql) -> &'static str {
        match self {
            #[cfg(feature = "postgres")]
            AnyDialect::Pg(d) => d.sql(pair),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.sql(pair),
        }
    }

    fn placeholder(&self, index: usize) -> String {
        match self {
            #[cfg(feature = "postgres")]
            AnyDialect::Pg(d) => d.placeholder(index),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.placeholder(index),
        }
    }

    fn list_predicate(&self, index: usize, count: usize) -> String {
        match self {
            #[cfg(feature = "postgres")]
            AnyDialect::Pg(d) => d.list_predicate(index, count),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.list_predicate(index, count),
        }
    }

    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDialect::Pg(d) => d.generate_ddl_body(owned, known),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.generate_ddl_body(owned, known),
        }
    }
}

impl QueryDialect for AnyDialect {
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
            AnyDialect::Pg(d) => d.render_select(
                meta,
                columns,
                raw,
                limits,
                extra_select,
                apply_default_limit,
            ),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.render_select(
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
            AnyDialect::Pg(d) => d.render_child_batch_plan(
                meta,
                columns,
                local_and_target_cols,
                child_query,
                is_many,
                extra_select,
                limits,
            ),
            #[cfg(feature = "sqlite")]
            AnyDialect::Sqlite(d) => d.render_child_batch_plan(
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
}

impl sealed::Sealed for AnyDb {}

impl HasDialect for AnyDb {
    type Dialect = AnyDialect;

    fn dialect(&self) -> &Self::Dialect {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(_) => &ANY_PG_DIALECT,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(_) => &ANY_SQLITE_DIALECT,
        }
    }
}

impl Db for AnyDb {
    fn in_transaction(&self) -> bool {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.in_transaction(),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.in_transaction(),
        }
    }

    async fn close(&self) {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.close().await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.close().await,
        }
    }

    async fn execute_raw(&self, sql: &str) -> Result<(), sqlx::Error> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.execute_raw(sql).await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.execute_raw(sql).await,
        }
    }

    async fn fetch_all_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> Result<Vec<DbRow>, sqlx::Error> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.fetch_all_raw(sql, args).await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.fetch_all_raw(sql, args).await,
        }
    }

    async fn fetch_optional_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> Result<Option<DbRow>, sqlx::Error> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.fetch_optional_raw(sql, args).await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.fetch_optional_raw(sql, args).await,
        }
    }

    async fn execute_with(&self, sql: String, args: DbArguments) -> Result<u64, sqlx::Error> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.execute_with(sql, args).await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.execute_with(sql, args).await,
        }
    }

    async fn transaction<T, E, F, Fut>(&self, f: F) -> Result<T, E>
    where
        T: Send,
        F: FnOnce(Self) -> Fut + Send,
        Fut: Future<Output = Result<T, E>> + Send,
        E: From<sqlx::Error> + Send,
    {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.transaction(move |tx| f(AnyDb::Pg(tx))).await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.transaction(move |tx| f(AnyDb::Sqlite(tx))).await,
        }
    }

    async fn check_schema(&self, models: &[TableMeta]) -> sqlx::Result<Vec<String>> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.check_schema(models).await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.check_schema(models).await,
        }
    }

    fn into_any(&self) -> AnyDb {
        self.clone()
    }
}

impl QueryExecutor for AnyDb {
    async fn execute_child_batches(
        &self,
        planned: &PlannedChildSql,
        key_batches: &[Vec<JoinKeyVal>],
    ) -> Result<Vec<DbRow>, query::Error> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.execute_child_batches(planned, key_batches).await,
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.execute_child_batches(planned, key_batches).await,
        }
    }
}

macro_rules! impl_executors {
    ($($variant:ident($db:ty)),+) => {

        impl<P: InsertRow> InsertExecutor<P> for AnyDb
        where
            $($db: InsertExecutor<P>,)+
        {
            async fn execute_insert<R: FromDbRow + Send>(
                &self,
                meta: &'static TableMeta,
                entries: &[P],
                returning_cols: &[&str],
                limits: InsertLimits,
            ) -> Result<Vec<R>, InsertError> {
                match self {
                    $(Self::$variant(db) => db.execute_insert(meta, entries, returning_cols, limits).await,)+
                }
            }
        }

        impl<P: PatchRow> PatchExecutor<P> for AnyDb
        where
            $($db: PatchExecutor<P>,)+
        {
            async fn execute_patch<R: FromDbRow + Send>(
                &self,
                meta: &'static TableMeta,
                entries: &[P],
                returning_cols: &[&str],
                limits: PatchLimits,
                result_key: fn(&R) -> String,
            ) -> Result<Vec<R>, PatchError> {
                match self {
                    $(Self::$variant(db) => db.execute_patch(meta, entries, returning_cols, limits, result_key).await,)+
                }
            }
        }

        impl<P: MergeRow> MergeExecutor<P> for AnyDb
        where
            $($db: MergeExecutor<P>,)+
        {
            async fn execute_merge<R: FromDbRow + Send>(
                &self,
                meta: &'static TableMeta,
                entries: &[P],
                returning_cols: &[&str],
                limits: MergeLimits,
                result_key: fn(&R) -> String,
            ) -> Result<Vec<MergeOutcome<R>>, MergeError> {
                match self {
                    $(Self::$variant(db) => db.execute_merge(meta, entries, returning_cols, limits, result_key).await,)+
                }
            }
        }

        impl<K: DeleteKey> DeleteExecutor<K> for AnyDb
        where
            $($db: DeleteExecutor<K>,)+
        {
            async fn execute_delete<R: FromDbRow + Send>(
                &self,
                meta: &'static TableMeta,
                entries: &[K],
                returning_cols: &[&str],
                limits: DeleteLimits,
                result_key: fn(&R) -> String,
            ) -> Result<Vec<R>, DeleteError> {
                match self {
                    $(Self::$variant(db) => db.execute_delete(meta, entries, returning_cols, limits, result_key).await,)+
                }
            }
        }
    };
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
impl_executors!(Pg(PgDb), Sqlite(SqliteDb));
#[cfg(all(feature = "postgres", not(feature = "sqlite")))]
impl_executors!(Pg(PgDb));
#[cfg(all(feature = "sqlite", not(feature = "postgres")))]
impl_executors!(Sqlite(SqliteDb));
