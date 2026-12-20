use crate::db::Db;
use crate::db::DeleteError;
use crate::db::DeleteExecutor;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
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
use crate::db::PatchError;
use crate::db::PatchExecutor;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::PlannedChildSql;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use crate::db::pool::sealed;
#[cfg(feature = "postgres")]
use crate::db::postgres::PgDb;
use crate::db::query;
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

impl sealed::Sealed for AnyDb {}

impl HasDialect for AnyDb {
    type Dialect = dyn SqlDialect;

    fn dialect(&self) -> &Self::Dialect {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.dialect(),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.dialect(),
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
