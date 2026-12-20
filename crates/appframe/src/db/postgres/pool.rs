//! PostgreSQL database handle backed by a `PgPool` or an active transaction connection.

use crate::db::DeleteDialect;
use crate::db::DeleteError;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::FromDbRow;
use crate::db::InsertError;
use crate::db::InsertRow;
use crate::db::JoinKeyVal;
use crate::db::MergeDialect;
use crate::db::MergeError;
use crate::db::MergeLimits;
use crate::db::MergeOutcome;
use crate::db::MergeRow;
use crate::db::Meta;
use crate::db::PatchDialect;
use crate::db::PatchError;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::PlannedChildSql;
use crate::db::Postgres;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::RenderedDelete;
use crate::db::RenderedInsert;
use crate::db::RenderedMerge;
use crate::db::RenderedPatch;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use crate::db::pool::AnyDb;
use crate::db::pool::Db;
use crate::db::pool::DbHandle;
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

    /// Returns [`Dialect::Postgres`].
    pub fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }
}

impl sealed::Sealed for PgDb {}

impl SqlDialect for PgDb {
    fn dialect(&self) -> Dialect {
        Postgres.dialect()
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
        Postgres.render_select(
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
        Postgres.render_child_batch_plan(
            meta,
            columns,
            local_and_target_cols,
            child_query,
            is_many,
            extra_select,
            limits,
        )
    }

    fn render_insert<P: InsertRow>(
        &self,
        meta: &TableMeta,
        entries: &[P],
    ) -> Result<Vec<RenderedInsert>, InsertError> {
        Postgres.render_insert(meta, entries)
    }

    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>> {
        Postgres.generate_ddl_body(owned, known)
    }
}

impl<P: PatchRow> PatchDialect<P> for PgDb {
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

impl<P: MergeRow> MergeDialect<P> for PgDb {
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

impl<K: DeleteKey> DeleteDialect<K> for PgDb {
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

    async fn execute_patch<P, R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: PatchLimits,
        result_key: fn(&R) -> String,
    ) -> Result<Vec<R>, PatchError>
    where
        P: PatchRow,
        R: FromDbRow + Send,
    {
        super::patch::execute(self, meta, entries, returning_cols, limits, result_key).await
    }

    async fn execute_merge<P, R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: MergeLimits,
        result_key: fn(&R) -> String,
    ) -> Result<Vec<MergeOutcome<R>>, MergeError>
    where
        P: MergeRow,
        R: FromDbRow + Send,
    {
        super::merge::execute(self, meta, entries, returning_cols, limits, result_key).await
    }

    async fn execute_delete<K, R>(
        &self,
        meta: &'static TableMeta,
        entries: &[K],
        returning_cols: &[&str],
        limits: DeleteLimits,
        result_key: fn(&R) -> String,
    ) -> Result<Vec<R>, DeleteError>
    where
        K: DeleteKey,
        R: FromDbRow + Send,
    {
        super::delete::execute(self, meta, entries, returning_cols, limits, result_key).await
    }

    async fn check_schema(&self, models: &[TableMeta]) -> sqlx::Result<Vec<String>> {
        super::schema::check_db(self, models).await
    }

    fn into_any(&self) -> AnyDb {
        AnyDb::Pg(self.clone())
    }
}
