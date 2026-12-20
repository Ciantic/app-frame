//! Database trait, generic pool/transaction handle, and runtime-dispatched `AnyDb` wrapper.

use crate::db::DeleteError;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::FromDbRow;
use crate::db::InsertError;
use crate::db::InsertRow;
use crate::db::JoinKeyVal;
use crate::db::MergeError;
use crate::db::MergeLimits;
use crate::db::MergeOutcome;
use crate::db::MergeRow;
use crate::db::Meta;
use crate::db::PatchError;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::PlannedChildSql;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::RenderedInsert;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
#[cfg(feature = "postgres")]
use crate::db::postgres::PgDb;
use crate::db::query;
#[cfg(feature = "sqlite")]
use crate::db::sqlite::SqliteDb;
use sqlx::AssertSqlSafe;
use sqlx::Database;
use sqlx::Executor;
use sqlx::IntoArguments;
#[cfg(feature = "postgres")]
use sqlx::PgPool;
use sqlx::Pool;
#[cfg(feature = "sqlite")]
use sqlx::SqlitePool;
use sqlx::Transaction;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use tokio::sync::Mutex;

pub(crate) mod sealed {
    pub trait Sealed {}
}

#[derive(Debug)]
pub(crate) struct TxState<DB: Database> {
    pub(crate) conn: Mutex<Option<Transaction<'static, DB>>>,
    pub(crate) next_savepoint: AtomicU64,
}

#[derive(Debug)]
pub(crate) enum HandleInner<DB: Database> {
    Pool(Pool<DB>),
    Tx(Arc<TxState<DB>>),
}

impl<DB: Database> Clone for HandleInner<DB> {
    fn clone(&self) -> Self {
        match self {
            HandleInner::Pool(pool) => HandleInner::Pool(pool.clone()),
            HandleInner::Tx(state) => HandleInner::Tx(Arc::clone(state)),
        }
    }
}

/// Cloneable pool-or-transaction handle shared by `PgDb` and `SqliteDb`.
#[derive(Debug)]
pub(crate) struct DbHandle<DB: Database> {
    pub(crate) inner: HandleInner<DB>,
}

impl<DB: Database> Clone for DbHandle<DB> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<DB: Database> DbHandle<DB> {
    pub(crate) fn from_pool(pool: Pool<DB>) -> Self {
        Self {
            inner: HandleInner::Pool(pool),
        }
    }

    pub(crate) fn from_tx(state: Arc<TxState<DB>>) -> Self {
        Self {
            inner: HandleInner::Tx(state),
        }
    }

    pub(crate) fn pool(&self) -> Option<&Pool<DB>> {
        match &self.inner {
            HandleInner::Pool(pool) => Some(pool),
            HandleInner::Tx(_) => None,
        }
    }

    pub(crate) fn in_transaction(&self) -> bool {
        matches!(&self.inner, HandleInner::Tx(_))
    }

    pub(crate) fn savepoint_counter(&self) -> Option<&AtomicU64> {
        match &self.inner {
            HandleInner::Pool(_) => None,
            HandleInner::Tx(state) => Some(&state.next_savepoint),
        }
    }

    pub(crate) async fn close(&self) {
        if let HandleInner::Pool(pool) = &self.inner {
            pool.close().await;
        }
    }

    pub(crate) async fn execute_raw(&self, sql: &str) -> Result<(), sqlx::Error>
    where
        for<'c> &'c Pool<DB>: Executor<'c, Database = DB>,
        for<'c> &'c mut DB::Connection: Executor<'c, Database = DB>,
    {
        match &self.inner {
            HandleInner::Pool(pool) => {
                sqlx::raw_sql(AssertSqlSafe(sql)).execute(pool).await?;
                Ok(())
            }
            HandleInner::Tx(state) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                sqlx::raw_sql(AssertSqlSafe(sql)).execute(conn).await?;
                Ok(())
            }
        }
    }

    pub(crate) async fn fetch_all(
        &self,
        sql: String,
        args: DB::Arguments,
    ) -> Result<Vec<DB::Row>, sqlx::Error>
    where
        for<'c> &'c Pool<DB>: Executor<'c, Database = DB>,
        for<'c> &'c mut DB::Connection: Executor<'c, Database = DB>,
        DB::Arguments: IntoArguments<DB>,
    {
        match &self.inner {
            HandleInner::Pool(pool) => {
                sqlx::query_with(AssertSqlSafe(sql), args)
                    .fetch_all(pool)
                    .await
            }
            HandleInner::Tx(state) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                sqlx::query_with(AssertSqlSafe(sql), args)
                    .fetch_all(conn)
                    .await
            }
        }
    }

    pub(crate) async fn fetch_optional(
        &self,
        sql: String,
        args: DB::Arguments,
    ) -> Result<Option<DB::Row>, sqlx::Error>
    where
        for<'c> &'c Pool<DB>: Executor<'c, Database = DB>,
        for<'c> &'c mut DB::Connection: Executor<'c, Database = DB>,
        DB::Arguments: IntoArguments<DB>,
    {
        match &self.inner {
            HandleInner::Pool(pool) => {
                sqlx::query_with(AssertSqlSafe(sql), args)
                    .fetch_optional(pool)
                    .await
            }
            HandleInner::Tx(state) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                sqlx::query_with(AssertSqlSafe(sql), args)
                    .fetch_optional(conn)
                    .await
            }
        }
    }

    pub(crate) async fn execute_with(
        &self,
        sql: String,
        args: DB::Arguments,
    ) -> Result<u64, sqlx::Error>
    where
        for<'c> &'c Pool<DB>: Executor<'c, Database = DB>,
        for<'c> &'c mut DB::Connection: Executor<'c, Database = DB>,
        DB::Arguments: IntoArguments<DB>,
        DB::QueryResult: HasRowsAffected,
    {
        match &self.inner {
            HandleInner::Pool(pool) => Ok(sqlx::query_with(AssertSqlSafe(sql), args)
                .execute(pool)
                .await?
                .rows_affected()),
            HandleInner::Tx(state) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                Ok(sqlx::query_with(AssertSqlSafe(sql), args)
                    .execute(conn)
                    .await?
                    .rows_affected())
            }
        }
    }
}

pub(crate) trait HasRowsAffected {
    fn rows_affected(&self) -> u64;
}

#[cfg(feature = "postgres")]
impl HasRowsAffected for sqlx::postgres::PgQueryResult {
    fn rows_affected(&self) -> u64 {
        sqlx::postgres::PgQueryResult::rows_affected(self)
    }
}

#[cfg(feature = "sqlite")]
impl HasRowsAffected for sqlx::sqlite::SqliteQueryResult {
    fn rows_affected(&self) -> u64 {
        sqlx::sqlite::SqliteQueryResult::rows_affected(self)
    }
}

pub(crate) async fn run_transaction<DB, D, T, E, F, Fut>(
    tx: Transaction<'static, DB>,
    wrap: fn(Arc<TxState<DB>>) -> D,
    f: F,
) -> Result<T, E>
where
    DB: Database,
    F: FnOnce(D) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    E: From<sqlx::Error>,
{
    let state = Arc::new(TxState {
        conn: Mutex::new(Some(tx)),
        next_savepoint: AtomicU64::new(0),
    });
    let result = f(wrap(Arc::clone(&state))).await;
    let tx = state
        .conn
        .lock()
        .await
        .take()
        .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
    if result.is_ok() {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    result
}

pub(crate) async fn run_savepoint<D, T, E, F, Fut>(
    db: &D,
    counter: &AtomicU64,
    f: F,
) -> Result<T, E>
where
    D: Db,
    F: FnOnce(D) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    E: From<sqlx::Error>,
{
    let id = counter.fetch_add(1, Ordering::Relaxed);
    let sp = format!("dbkit_sp_{id}");
    db.execute_raw(&format!("SAVEPOINT {sp}")).await?;
    let result = f(db.clone()).await;
    if result.is_err() {
        db.execute_raw(&format!("ROLLBACK TO SAVEPOINT {sp}"))
            .await?;
    }
    db.execute_raw(&format!("RELEASE SAVEPOINT {sp}")).await?;
    result
}

/// Sealed trait implemented by `PgDb`, `SqliteDb`, and `AnyDb`.
pub trait Db: SqlDialect + sealed::Sealed + Clone + fmt::Debug + Send + Sync + 'static {
    /// Returns `true` when this handle is bound to an active transaction.
    fn in_transaction(&self) -> bool;

    /// Closes the underlying pool if pool-backed; no-op inside a transaction.
    fn close(&self) -> impl Future<Output = ()> + Send;

    /// Executes a raw multi-statement SQL script (e.g. DDL) against the active pool or transaction.
    fn execute_raw(&self, sql: &str) -> impl Future<Output = Result<(), sqlx::Error>> + Send;

    /// Executes a parameterized query and returns all rows as [`DbRow`].
    fn fetch_all_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> impl Future<Output = Result<Vec<DbRow>, sqlx::Error>> + Send;

    /// Executes a parameterized query and returns exactly one row as [`DbRow`].
    fn fetch_one_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> impl Future<Output = Result<DbRow, sqlx::Error>> + Send {
        async move {
            self.fetch_optional_raw(sql, args)
                .await?
                .ok_or(sqlx::Error::RowNotFound)
        }
    }

    /// Executes a parameterized query and returns at most one row as [`DbRow`].
    fn fetch_optional_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> impl Future<Output = Result<Option<DbRow>, sqlx::Error>> + Send;

    /// Executes a parameterized statement and returns the number of affected rows.
    fn execute_with(
        &self,
        sql: String,
        args: DbArguments,
    ) -> impl Future<Output = Result<u64, sqlx::Error>> + Send;

    /// Runs `f` inside a transaction (`BEGIN`/`BEGIN IMMEDIATE`) or a savepoint when already in one.
    fn transaction<T, E, F, Fut>(&self, f: F) -> impl Future<Output = Result<T, E>> + Send
    where
        T: Send,
        F: FnOnce(Self) -> Fut + Send,
        Fut: Future<Output = Result<T, E>> + Send,
        E: From<sqlx::Error> + Send;

    #[doc(hidden)]
    fn execute_child_batches(
        &self,
        planned: &PlannedChildSql,
        key_batches: &[Vec<JoinKeyVal>],
    ) -> impl Future<Output = Result<Vec<DbRow>, query::Error>> + Send;

    #[doc(hidden)]
    fn execute_patch<P, R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: PatchLimits,
        result_key: fn(&R) -> String,
    ) -> impl Future<Output = Result<Vec<R>, PatchError>> + Send
    where
        P: PatchRow,
        R: FromDbRow + Send;

    #[doc(hidden)]
    fn execute_merge<P, R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: MergeLimits,
        result_key: fn(&R) -> String,
    ) -> impl Future<Output = Result<Vec<MergeOutcome<R>>, MergeError>> + Send
    where
        P: MergeRow,
        R: FromDbRow + Send;

    #[doc(hidden)]
    fn execute_delete<K, R>(
        &self,
        meta: &'static TableMeta,
        entries: &[K],
        returning_cols: &[&str],
        limits: DeleteLimits,
        result_key: fn(&R) -> String,
    ) -> impl Future<Output = Result<Vec<R>, DeleteError>> + Send
    where
        K: DeleteKey,
        R: FromDbRow + Send;

    #[doc(hidden)]
    fn check_schema(
        &self,
        models: &[TableMeta],
    ) -> impl Future<Output = sqlx::Result<Vec<String>>> + Send;

    #[doc(hidden)]
    fn into_any(&self) -> AnyDb;
}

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

    /// Returns the active [`Dialect`] of the wrapped handle.
    pub fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.dialect(),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.dialect(),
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

impl SqlDialect for AnyDb {
    fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.dialect(),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.dialect(),
        }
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
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.render_select(
                meta,
                columns,
                raw,
                limits,
                extra_select,
                apply_default_limit,
            ),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.render_select(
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
            AnyDb::Pg(db) => db.render_child_batch_plan(
                meta,
                columns,
                local_and_target_cols,
                child_query,
                is_many,
                extra_select,
                limits,
            ),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.render_child_batch_plan(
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

    fn render_insert<P: InsertRow>(
        &self,
        meta: &TableMeta,
        entries: &[P],
    ) -> Result<Vec<RenderedInsert>, InsertError> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.render_insert(meta, entries),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.render_insert(meta, entries),
        }
    }

    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>> {
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => db.generate_ddl_body(owned, known),
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => db.generate_ddl_body(owned, known),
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
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => {
                db.execute_patch(meta, entries, returning_cols, limits, result_key)
                    .await
            }
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => {
                db.execute_patch(meta, entries, returning_cols, limits, result_key)
                    .await
            }
        }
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
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => {
                db.execute_merge(meta, entries, returning_cols, limits, result_key)
                    .await
            }
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => {
                db.execute_merge(meta, entries, returning_cols, limits, result_key)
                    .await
            }
        }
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
        match self {
            #[cfg(feature = "postgres")]
            AnyDb::Pg(db) => {
                db.execute_delete(meta, entries, returning_cols, limits, result_key)
                    .await
            }
            #[cfg(feature = "sqlite")]
            AnyDb::Sqlite(db) => {
                db.execute_delete(meta, entries, returning_cols, limits, result_key)
                    .await
            }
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
