//! Database handle supporting pool-backed execution and transparent savepoint-nested transactions.

use futures_core::Stream;
use futures_core::future::BoxFuture;
use futures_core::stream::BoxStream;
use sqlx::AssertSqlSafe;
use sqlx::Either;
use sqlx::Execute;
use sqlx::Executor;
use sqlx::PgPool;
use sqlx::Postgres;
use sqlx::SqlStr;
use sqlx::pool::PoolConnection;
use sqlx::postgres::PgQueryResult;
use sqlx::postgres::PgRow;
use sqlx::postgres::PgStatement;
use sqlx::postgres::PgTypeInfo;
use std::future::Future;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::task::Context;
use std::task::Poll;
use tokio::sync::Mutex;

/// A cloneable database handle backed by either a `PgPool` or an active transaction connection.
#[derive(Clone, Debug)]
pub struct Db {
    inner: DbInner,
}

#[derive(Clone, Debug)]
enum DbInner {
    Pool(PgPool),
    Tx(Arc<TxState>),
}

#[derive(Debug)]
struct TxState {
    conn: Mutex<Option<PoolConnection<Postgres>>>,
    next_savepoint: AtomicU64,
}

impl From<PgPool> for Db {
    fn from(pool: PgPool) -> Self {
        Self::from_pool(pool)
    }
}

impl Db {
    /// Wraps an existing `PgPool`.
    pub fn from_pool(pool: PgPool) -> Self {
        Self {
            inner: DbInner::Pool(pool),
        }
    }

    /// Connects a new `PgPool` to `url` and wraps it in a `Db`.
    pub async fn connect(url: &str) -> Result<Self, sqlx::Error> {
        let pool = PgPool::connect(url).await?;
        Ok(Self::from_pool(pool))
    }

    /// Returns `true` when this handle is bound to an active transaction.
    pub fn in_transaction(&self) -> bool {
        matches!(self.inner, DbInner::Tx(_))
    }

    /// Returns the underlying `PgPool` when not inside a transaction.
    pub fn pool(&self) -> Option<&PgPool> {
        match &self.inner {
            DbInner::Pool(pool) => Some(pool),
            DbInner::Tx(_) => None,
        }
    }

    /// Closes the underlying pool if this is a pool-backed handle; no-op inside a transaction.
    pub async fn close(&self) {
        if let DbInner::Pool(pool) = &self.inner {
            pool.close().await;
        }
    }

    /// Runs `f` inside a transaction (`BEGIN`/`COMMIT`) or a savepoint when already in one.
    pub async fn transaction<T, E, F, Fut>(&self, f: F) -> Result<T, E>
    where
        F: FnOnce(Db) -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: From<sqlx::Error>,
    {
        match &self.inner {
            DbInner::Pool(pool) => {
                let mut conn = pool.acquire().await?;
                Executor::execute(&mut *conn, "BEGIN").await?;
                let state = Arc::new(TxState {
                    conn: Mutex::new(Some(conn)),
                    next_savepoint: AtomicU64::new(0),
                });
                let tx_db = Db {
                    inner: DbInner::Tx(Arc::clone(&state)),
                };
                let result = f(tx_db).await;
                let mut guard = state.conn.lock().await;
                let conn = guard.take();
                drop(guard);

                match result {
                    Ok(value) => {
                        let mut conn = conn.ok_or_else(|| {
                            sqlx::Error::Protocol("transaction already finished".into())
                        })?;
                        Executor::execute(&mut *conn, "COMMIT").await?;
                        Ok(value)
                    }
                    Err(err) => {
                        if let Some(mut conn) = conn {
                            let _ = Executor::execute(&mut *conn, "ROLLBACK").await;
                        }
                        Err(err)
                    }
                }
            }
            DbInner::Tx(state) => {
                let id = state.next_savepoint.fetch_add(1, Ordering::Relaxed);
                let sp = format!("dbkit_sp_{id}");
                {
                    let mut guard = state.conn.lock().await;
                    let conn = guard.as_deref_mut().ok_or_else(|| {
                        sqlx::Error::Protocol("transaction already finished".into())
                    })?;
                    let sql = format!("SAVEPOINT {sp}");
                    Executor::execute(conn, AssertSqlSafe(sql)).await?;
                }

                let result = f(self.clone()).await;

                match result {
                    Ok(value) => {
                        let mut guard = state.conn.lock().await;
                        let conn = guard.as_deref_mut().ok_or_else(|| {
                            sqlx::Error::Protocol("transaction already finished".into())
                        })?;
                        let sql = format!("RELEASE SAVEPOINT {sp}");
                        Executor::execute(conn, AssertSqlSafe(sql)).await?;
                        Ok(value)
                    }
                    Err(err) => {
                        let mut guard = state.conn.lock().await;
                        if let Some(conn) = guard.as_deref_mut() {
                            let rollback = format!("ROLLBACK TO SAVEPOINT {sp}");
                            let _ = Executor::execute(&mut *conn, AssertSqlSafe(rollback)).await;
                            let release = format!("RELEASE SAVEPOINT {sp}");
                            let _ = Executor::execute(conn, AssertSqlSafe(release)).await;
                        }
                        Err(err)
                    }
                }
            }
        }
    }
}

type FetchManyItem = Result<Either<PgQueryResult, PgRow>, sqlx::Error>;

enum TxFetchManyStream<'e> {
    Pending(BoxFuture<'e, Vec<FetchManyItem>>),
    Ready(std::vec::IntoIter<FetchManyItem>),
}

impl<'e> Stream for TxFetchManyStream<'e> {
    type Item = FetchManyItem;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            match &mut *self {
                TxFetchManyStream::Pending(fut) => match fut.as_mut().poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(items) => {
                        *self = TxFetchManyStream::Ready(items.into_iter());
                    }
                },
                TxFetchManyStream::Ready(iter) => return Poll::Ready(iter.next()),
            }
        }
    }
}

impl<'c> Executor<'c> for &'c Db {
    type Database = Postgres;

    fn fetch_many<'e, 'q: 'e, E>(
        self,
        query: E,
    ) -> BoxStream<'e, Result<Either<PgQueryResult, PgRow>, sqlx::Error>>
    where
        'c: 'e,
        E: Execute<'q, Self::Database> + 'q,
    {
        match &self.inner {
            DbInner::Pool(pool) => pool.fetch_many(query),
            DbInner::Tx(state) => {
                let state = Arc::clone(state);
                // Drain under the lock so yielding rows never holds the mutex across caller awaits.
                let fut: BoxFuture<'e, Vec<FetchManyItem>> = Box::pin(async move {
                    let mut guard = state.conn.lock().await;
                    let Some(conn) = guard.as_deref_mut() else {
                        return vec![Err(sqlx::Error::Protocol(
                            "transaction already finished".into(),
                        ))];
                    };
                    let mut stream = conn.fetch_many(query);
                    let mut items = Vec::new();
                    while let Some(item) = poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
                        items.push(item);
                    }
                    items
                });
                Box::pin(TxFetchManyStream::Pending(fut))
            }
        }
    }

    fn fetch_optional<'e, 'q: 'e, E>(
        self,
        query: E,
    ) -> BoxFuture<'e, Result<Option<PgRow>, sqlx::Error>>
    where
        'c: 'e,
        E: Execute<'q, Self::Database> + 'q,
    {
        match &self.inner {
            DbInner::Pool(pool) => pool.fetch_optional(query),
            DbInner::Tx(state) => {
                let state = Arc::clone(state);
                Box::pin(async move {
                    let mut guard = state.conn.lock().await;
                    let conn = guard.as_deref_mut().ok_or_else(|| {
                        sqlx::Error::Protocol("transaction already finished".into())
                    })?;
                    conn.fetch_optional(query).await
                })
            }
        }
    }

    fn prepare_with<'e>(
        self,
        sql: SqlStr,
        parameters: &'e [PgTypeInfo],
    ) -> BoxFuture<'e, Result<PgStatement, sqlx::Error>>
    where
        'c: 'e,
    {
        match &self.inner {
            DbInner::Pool(pool) => pool.prepare_with(sql, parameters),
            DbInner::Tx(state) => {
                let state = Arc::clone(state);
                Box::pin(async move {
                    let mut guard = state.conn.lock().await;
                    let conn = guard.as_deref_mut().ok_or_else(|| {
                        sqlx::Error::Protocol("transaction already finished".into())
                    })?;
                    conn.prepare_with(sql, parameters).await
                })
            }
        }
    }
}
