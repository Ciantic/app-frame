//! SQLite database handle backed by a `SqlitePool` or an active transaction connection.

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
use crate::db::MergeStep;
use crate::db::Meta;
use crate::db::PatchDialect;
use crate::db::PatchError;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::PlannedChildSql;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::RenderedDelete;
use crate::db::RenderedInsert;
use crate::db::RenderedPatch;
use crate::db::SqlDialect;
use crate::db::Sqlite;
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
use sqlx::Sqlite as SqlxSqlite;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::sqlite::SqliteJournalMode;
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::sqlite::SqliteSynchronous;
use std::future::Future;
use std::str::FromStr;
use std::time::Duration;

/// Cloneable SQLite database handle supporting pools and savepoint-nested transactions.
#[derive(Clone, Debug)]
pub struct SqliteDb {
    pub(crate) handle: DbHandle<SqlxSqlite>,
}

impl From<SqlitePool> for SqliteDb {
    fn from(pool: SqlitePool) -> Self {
        Self::from_pool(pool)
    }
}

impl SqliteDb {
    /// Use [`crate::db::sqlite::configure`] on the connection options before building a pool with decimal columns.
    pub fn from_pool(pool: SqlitePool) -> Self {
        Self {
            handle: DbHandle::from_pool(pool),
        }
    }

    /// Connects a new SQLite pool to `url` with foreign keys enabled and WAL mode for file databases.
    pub async fn connect(url: &str) -> Result<Self, sqlx::Error> {
        let is_memory =
            url == "sqlite::memory:" || url.ends_with(":memory:") || url.contains("mode=memory");
        let mut opts = crate::db::sqlite::configure(SqliteConnectOptions::from_str(url)?)
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        if !is_memory {
            opts = opts
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal);
        }
        let mut pool_opts = SqlitePoolOptions::new();
        if is_memory {
            pool_opts = pool_opts.max_connections(1);
        }
        let pool = pool_opts.connect_with(opts).await?;
        Ok(Self::from_pool(pool))
    }

    /// Opens an isolated single-connection in-memory SQLite database with foreign keys enabled.
    pub async fn connect_memory() -> Result<Self, sqlx::Error> {
        Self::connect("sqlite::memory:").await
    }

    /// Returns the underlying `SqlitePool` when not inside a transaction.
    pub fn pool(&self) -> Option<&SqlitePool> {
        self.handle.pool()
    }

    /// Returns [`Dialect::Sqlite`].
    pub fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }
}

impl sealed::Sealed for SqliteDb {}

impl SqlDialect for SqliteDb {
    fn dialect(&self) -> Dialect {
        Sqlite.dialect()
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
        Sqlite.render_select(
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
        Sqlite.render_child_batch_plan(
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
        Sqlite.render_insert(meta, entries)
    }

    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>> {
        Sqlite.generate_ddl_body(owned, known)
    }
}

impl<P: PatchRow> PatchDialect<P> for SqliteDb {
    type Output = Vec<RenderedPatch>;

    fn render_patch(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: PatchLimits,
    ) -> Result<Self::Output, PatchError> {
        Sqlite.render_patch(entries, returning, limits)
    }
}

impl<P: MergeRow> MergeDialect<P> for SqliteDb {
    type Output = Vec<MergeStep>;

    fn render_merge(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: MergeLimits,
    ) -> Result<Self::Output, MergeError> {
        Sqlite.render_merge(entries, returning, limits)
    }
}

impl<K: DeleteKey> DeleteDialect<K> for SqliteDb {
    type Output = Vec<RenderedDelete>;

    fn render_delete(
        &self,
        entries: &[K],
        returning: &[&str],
        limits: DeleteLimits,
    ) -> Result<Self::Output, DeleteError> {
        Sqlite.render_delete(entries, returning, limits)
    }
}

impl Db for SqliteDb {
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
            DbArguments::Sqlite(sq_args) => Ok(self
                .handle
                .fetch_all(sql, sq_args)
                .await?
                .into_iter()
                .map(DbRow::Sqlite)
                .collect()),
            #[cfg(feature = "postgres")]
            DbArguments::Pg(_) => Err(sqlx::Error::Protocol(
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
            DbArguments::Sqlite(sq_args) => Ok(self
                .handle
                .fetch_optional(sql, sq_args)
                .await?
                .map(DbRow::Sqlite)),
            #[cfg(feature = "postgres")]
            DbArguments::Pg(_) => Err(sqlx::Error::Protocol(
                "query arguments dialect does not match database handle".into(),
            )),
        }
    }

    async fn execute_with(&self, sql: String, args: DbArguments) -> Result<u64, sqlx::Error> {
        match args {
            DbArguments::Sqlite(sq_args) => self.handle.execute_with(sql, sq_args).await,
            #[cfg(feature = "postgres")]
            DbArguments::Pg(_) => Err(sqlx::Error::Protocol(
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
        let tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        run_transaction(
            tx,
            |state| SqliteDb {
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
        AnyDb::Sqlite(self.clone())
    }
}
