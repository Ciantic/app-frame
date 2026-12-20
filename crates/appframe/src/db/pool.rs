//! Shared database and transaction handles.

use crate::db::AnyDb;
use crate::db::HasDialect;
use crate::db::JoinKeyVal;
use crate::db::PlannedChildSql;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use crate::db::query;
use sqlx::AssertSqlSafe;
use sqlx::Database;
use sqlx::Executor;
use sqlx::IntoArguments;
use sqlx::Pool;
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
pub trait Db: HasDialect + sealed::Sealed + Clone + fmt::Debug + Send + Sync + 'static {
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
    fn check_schema(
        &self,
        models: &[TableMeta],
    ) -> impl Future<Output = sqlx::Result<Vec<String>>> + Send;

    #[doc(hidden)]
    fn into_any(&self) -> AnyDb;
}
