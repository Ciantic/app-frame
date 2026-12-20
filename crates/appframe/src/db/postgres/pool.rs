//! PostgreSQL database handle backed by a `PgPool` or an active transaction connection.

use crate::db::Dialect;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use crate::db::pool::AnyDb;
use crate::db::pool::BackendRef;
use crate::db::pool::Db;
use crate::db::pool::DbHandle;
use crate::db::pool::HandleInner;
use crate::db::pool::run_savepoint;
use crate::db::pool::run_transaction;
use crate::db::pool::sealed;
use crate::db::postgres::schema::check_live_schema_against_models;
use sqlx::PgPool;
use sqlx::Postgres;
use std::future::Future;

/// Cloneable PostgreSQL database handle supporting pools and savepoint-nested transactions.
#[derive(Clone, Debug)]
pub struct PgDb {
    pub(crate) handle: DbHandle<Postgres>,
}

impl From<PgPool> for PgDb {
    fn from(pool: PgPool) -> Self {
        Self::from_pool(pool)
    }
}

impl PgDb {
    /// Wraps an existing `PgPool`.
    pub fn from_pool(pool: PgPool) -> Self {
        Self {
            handle: DbHandle::from_pool(pool),
        }
    }

    /// Connects a new PostgreSQL pool to `url`.
    pub async fn connect(url: &str) -> Result<Self, sqlx::Error> {
        let pool = PgPool::connect(url).await?;
        Ok(Self::from_pool(pool))
    }

    /// Returns the underlying `PgPool` when not inside a transaction.
    pub fn pool(&self) -> Option<&PgPool> {
        self.handle.pool()
    }

    pub(crate) async fn check_schema(&self, models: &[TableMeta]) -> sqlx::Result<Vec<String>> {
        match &self.handle.inner {
            HandleInner::Pool(pool) => {
                let mut conn = pool.acquire().await?;
                check_live_schema_against_models(&mut conn, models).await
            }
            HandleInner::Tx(state) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                check_live_schema_against_models(conn, models).await
            }
        }
    }
}

impl sealed::Sealed for PgDb {}

impl Db for PgDb {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }

    fn in_transaction(&self) -> bool {
        self.handle.in_transaction()
    }

    async fn close(&self) {
        self.handle.close().await;
    }

    async fn execute_raw(&self, sql: &str) -> Result<(), sqlx::Error> {
        self.handle.execute_raw(sql).await
    }

    async fn fetch_all_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> Result<Vec<DbRow>, sqlx::Error> {
        match args {
            DbArguments::Pg(pg_args) => Ok(self
                .handle
                .fetch_all(sql, pg_args)
                .await?
                .into_iter()
                .map(DbRow::Pg)
                .collect()),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(_) => Err(sqlx::Error::Protocol(
                "query arguments dialect does not match database handle".into(),
            )),
        }
    }

    async fn fetch_optional_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> Result<Option<DbRow>, sqlx::Error> {
        match args {
            DbArguments::Pg(pg_args) => Ok(self
                .handle
                .fetch_optional(sql, pg_args)
                .await?
                .map(DbRow::Pg)),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(_) => Err(sqlx::Error::Protocol(
                "query arguments dialect does not match database handle".into(),
            )),
        }
    }

    async fn execute_with(&self, sql: String, args: DbArguments) -> Result<u64, sqlx::Error> {
        match args {
            DbArguments::Pg(pg_args) => self.handle.execute_with(sql, pg_args).await,
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(_) => Err(sqlx::Error::Protocol(
                "query arguments dialect does not match database handle".into(),
            )),
        }
    }

    async fn transaction<T, E, F, Fut>(&self, f: F) -> Result<T, E>
    where
        T: Send,
        F: FnOnce(Self) -> Fut + Send,
        Fut: Future<Output = Result<T, E>> + Send,
        E: From<sqlx::Error> + Send,
    {
        if let Some(counter) = self.handle.savepoint_counter() {
            return run_savepoint(self, counter, f).await;
        }
        let Some(pool) = self.handle.pool() else {
            return Err(sqlx::Error::Protocol("transaction already finished".into()).into());
        };
        let tx = pool.begin().await?;
        run_transaction(
            tx,
            |state| PgDb {
                handle: DbHandle::from_tx(state),
            },
            f,
        )
        .await
    }

    fn as_backend(&self) -> BackendRef<'_> {
        BackendRef::Postgres(self)
    }

    fn into_any(&self) -> AnyDb {
        AnyDb::Pg(self.clone())
    }
}
