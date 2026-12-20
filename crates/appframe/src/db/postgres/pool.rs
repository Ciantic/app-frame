//! PostgreSQL database handle backed by a `PgPool` or an active transaction connection.

use super::delete::PgDeleteKey;
use super::merge::PgMergeRow;
use super::patch::PgPatchRow;
use crate::db::AnyDb;
use crate::db::DeleteDialect;
use crate::db::DeleteError;
use crate::db::DeleteLimits;
use crate::db::HasDialect;
use crate::db::JoinKeyVal;
use crate::db::MergeDialect;
use crate::db::MergeError;
use crate::db::MergeLimits;
use crate::db::PatchDialect;
use crate::db::PatchError;
use crate::db::PatchLimits;
use crate::db::PlannedChildSql;
use crate::db::Postgres;
use crate::db::RenderedDelete;
use crate::db::RenderedMerge;
use crate::db::RenderedPatch;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use crate::db::pool::Db;
use crate::db::pool::DbHandle;
use crate::db::pool::HasRowsAffected;
use crate::db::pool::run_savepoint;
use crate::db::pool::run_transaction;
use crate::db::pool::sealed;
use crate::db::query;
use sqlx::PgPool;
use sqlx::Postgres as SqlxPostgres;
use std::future::Future;

/// Cloneable PostgreSQL database handle supporting pools and savepoint-nested transactions.
#[derive(Clone, Debug)]
pub struct PgDb {
    pub(crate) handle: DbHandle<SqlxPostgres>,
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
}

impl sealed::Sealed for PgDb {}

impl HasDialect for PgDb {
    type Dialect = Postgres;

    fn dialect(&self) -> &Self::Dialect {
        &Postgres
    }
}

impl<P: PgPatchRow> PatchDialect<P> for PgDb {
    type Output = RenderedPatch;

    fn render_patch(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: PatchLimits,
    ) -> Result<Self::Output, PatchError> {
        Postgres.render_patch(entries, returning, limits)
    }
}

impl<P: PgMergeRow> MergeDialect<P> for PgDb {
    type Output = RenderedMerge;

    fn render_merge(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: MergeLimits,
    ) -> Result<Self::Output, MergeError> {
        Postgres.render_merge(entries, returning, limits)
    }
}

impl<K: PgDeleteKey> DeleteDialect<K> for PgDb {
    type Output = RenderedDelete;

    fn render_delete(
        &self,
        entries: &[K],
        returning: &[&str],
        limits: DeleteLimits,
    ) -> Result<Self::Output, DeleteError> {
        Postgres.render_delete(entries, returning, limits)
    }
}

impl Db for PgDb {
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

    async fn execute_child_batches(
        &self,
        planned: &PlannedChildSql,
        key_batches: &[Vec<JoinKeyVal>],
    ) -> Result<Vec<DbRow>, query::Error> {
        super::plan::execute_batches(self, planned, key_batches).await
    }

    async fn check_schema(&self, models: &[TableMeta]) -> sqlx::Result<Vec<String>> {
        super::schema::check_db(self, models).await
    }

    fn into_any(&self) -> AnyDb {
        AnyDb::Pg(self.clone())
    }
}

impl HasRowsAffected for sqlx::postgres::PgQueryResult {
    fn rows_affected(&self) -> u64 {
        sqlx::postgres::PgQueryResult::rows_affected(self)
    }
}
