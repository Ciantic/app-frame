//! Database handle supporting pool-backed execution and savepoint-nested transactions across backends.

use crate::db::Dialect;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use sqlx::AssertSqlSafe;
use sqlx::Database;
#[cfg(feature = "postgres")]
use sqlx::PgPool;
#[cfg(feature = "postgres")]
use sqlx::Postgres;
#[cfg(feature = "sqlite")]
use sqlx::Sqlite;
#[cfg(feature = "sqlite")]
use sqlx::SqlitePool;
use sqlx::Transaction;
#[cfg(feature = "sqlite")]
use sqlx::sqlite::SqliteConnectOptions;
#[cfg(feature = "sqlite")]
use sqlx::sqlite::SqliteJournalMode;
#[cfg(feature = "sqlite")]
use sqlx::sqlite::SqlitePoolOptions;
#[cfg(feature = "sqlite")]
use sqlx::sqlite::SqliteSynchronous;
use std::future::Future;
#[cfg(feature = "sqlite")]
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
#[cfg(feature = "sqlite")]
use std::time::Duration;
use tokio::sync::Mutex;

/// A cloneable database handle backed by either a connection pool or an active transaction connection.
#[derive(Clone, Debug)]
pub struct Db {
    inner: DbInner,
}

#[derive(Clone, Debug)]
enum DbInner {
    #[cfg(feature = "postgres")]
    PgPool(PgPool),
    #[cfg(feature = "postgres")]
    PgTx(Arc<TxState<Postgres>>),
    #[cfg(feature = "sqlite")]
    SqlitePool(SqlitePool),
    #[cfg(feature = "sqlite")]
    SqliteTx(Arc<TxState<Sqlite>>),
}

#[derive(Debug)]
struct TxState<DB: Database> {
    conn: Mutex<Option<Transaction<'static, DB>>>,
    next_savepoint: AtomicU64,
}

#[cfg(feature = "postgres")]
impl From<PgPool> for Db {
    fn from(pool: PgPool) -> Self {
        Self::from_pg_pool(pool)
    }
}

#[cfg(feature = "sqlite")]
impl From<SqlitePool> for Db {
    fn from(pool: SqlitePool) -> Self {
        Self::from_sqlite_pool(pool)
    }
}

impl Db {
    /// Wraps an existing `PgPool`.
    #[cfg(feature = "postgres")]
    pub fn from_pg_pool(pool: PgPool) -> Self {
        Self {
            inner: DbInner::PgPool(pool),
        }
    }

    /// Use [`crate::db::sqlite::configure`] on the connection options before building a pool with decimal columns.
    #[cfg(feature = "sqlite")]
    pub fn from_sqlite_pool(pool: SqlitePool) -> Self {
        Self {
            inner: DbInner::SqlitePool(pool),
        }
    }

    /// Connects a new PostgreSQL pool to `url`.
    #[cfg(feature = "postgres")]
    pub async fn connect_postgres(url: &str) -> Result<Self, sqlx::Error> {
        let pool = PgPool::connect(url).await?;
        Ok(Self::from_pg_pool(pool))
    }

    /// Connects a new SQLite pool to `url` with foreign keys enabled and WAL mode for file databases.
    #[cfg(feature = "sqlite")]
    pub async fn connect_sqlite(url: &str) -> Result<Self, sqlx::Error> {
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
        Ok(Self::from_sqlite_pool(pool))
    }

    /// Opens an isolated single-connection in-memory SQLite database with foreign keys enabled.
    #[cfg(feature = "sqlite")]
    pub async fn connect_sqlite_memory() -> Result<Self, sqlx::Error> {
        Self::connect_sqlite("sqlite::memory:").await
    }

    /// Connects to `url`, selecting the backend by URL scheme (`postgres://`, `postgresql://`, or `sqlite:`).
    pub async fn connect(url: &str) -> Result<Self, sqlx::Error> {
        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            #[cfg(feature = "postgres")]
            {
                return Self::connect_postgres(url).await;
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
                return Self::connect_sqlite(url).await;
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

    /// Returns the active SQL dialect for this handle.
    pub fn dialect(&self) -> Dialect {
        match &self.inner {
            #[cfg(feature = "postgres")]
            DbInner::PgPool(_) | DbInner::PgTx(_) => Dialect::Postgres,
            #[cfg(feature = "sqlite")]
            DbInner::SqlitePool(_) | DbInner::SqliteTx(_) => Dialect::Sqlite,
        }
    }

    /// Returns `true` when this handle is bound to an active transaction.
    pub fn in_transaction(&self) -> bool {
        match &self.inner {
            #[cfg(feature = "postgres")]
            DbInner::PgTx(_) => true,
            #[cfg(feature = "sqlite")]
            DbInner::SqliteTx(_) => true,
            _ => false,
        }
    }

    /// Returns the underlying `PgPool` when backed by PostgreSQL and not inside a transaction.
    #[cfg(feature = "postgres")]
    pub fn pg_pool(&self) -> Option<&PgPool> {
        match &self.inner {
            DbInner::PgPool(pool) => Some(pool),
            _ => None,
        }
    }

    /// Returns the underlying `SqlitePool` when backed by SQLite and not inside a transaction.
    #[cfg(feature = "sqlite")]
    pub fn sqlite_pool(&self) -> Option<&SqlitePool> {
        match &self.inner {
            DbInner::SqlitePool(pool) => Some(pool),
            _ => None,
        }
    }

    /// Closes the underlying pool if this is a pool-backed handle; no-op inside a transaction.
    pub async fn close(&self) {
        match &self.inner {
            #[cfg(feature = "postgres")]
            DbInner::PgPool(pool) => pool.close().await,
            #[cfg(feature = "sqlite")]
            DbInner::SqlitePool(pool) => pool.close().await,
            _ => {}
        }
    }

    /// Executes a raw multi-statement SQL script (e.g. DDL) against the active pool or transaction.
    pub async fn execute_raw(&self, sql: &str) -> Result<(), sqlx::Error> {
        match &self.inner {
            #[cfg(feature = "postgres")]
            DbInner::PgPool(pool) => {
                sqlx::raw_sql(AssertSqlSafe(sql)).execute(pool).await?;
                Ok(())
            }
            #[cfg(feature = "postgres")]
            DbInner::PgTx(state) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                sqlx::raw_sql(AssertSqlSafe(sql)).execute(conn).await?;
                Ok(())
            }
            #[cfg(feature = "sqlite")]
            DbInner::SqlitePool(pool) => {
                sqlx::raw_sql(AssertSqlSafe(sql)).execute(pool).await?;
                Ok(())
            }
            #[cfg(feature = "sqlite")]
            DbInner::SqliteTx(state) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                sqlx::raw_sql(AssertSqlSafe(sql)).execute(conn).await?;
                Ok(())
            }
        }
    }

    /// Executes a parameterized query and returns all rows as [`DbRow`].
    pub async fn fetch_all_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> Result<Vec<DbRow>, sqlx::Error> {
        match (&self.inner, args) {
            #[cfg(feature = "postgres")]
            (DbInner::PgPool(pool), DbArguments::Pg(pg_args)) => {
                Ok(sqlx::query_with(AssertSqlSafe(sql), pg_args)
                    .fetch_all(pool)
                    .await?
                    .into_iter()
                    .map(DbRow::Pg)
                    .collect())
            }
            #[cfg(feature = "postgres")]
            (DbInner::PgTx(state), DbArguments::Pg(pg_args)) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                Ok(sqlx::query_with(AssertSqlSafe(sql), pg_args)
                    .fetch_all(conn)
                    .await?
                    .into_iter()
                    .map(DbRow::Pg)
                    .collect())
            }
            #[cfg(feature = "sqlite")]
            (DbInner::SqlitePool(pool), DbArguments::Sqlite(sq_args)) => {
                Ok(sqlx::query_with(AssertSqlSafe(sql), sq_args)
                    .fetch_all(pool)
                    .await?
                    .into_iter()
                    .map(DbRow::Sqlite)
                    .collect())
            }
            #[cfg(feature = "sqlite")]
            (DbInner::SqliteTx(state), DbArguments::Sqlite(sq_args)) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                Ok(sqlx::query_with(AssertSqlSafe(sql), sq_args)
                    .fetch_all(conn)
                    .await?
                    .into_iter()
                    .map(DbRow::Sqlite)
                    .collect())
            }
            #[cfg(all(feature = "postgres", feature = "sqlite"))]
            _ => Err(sqlx::Error::Protocol(
                "query arguments dialect does not match database handle".into(),
            )),
        }
    }

    /// Executes a parameterized query and returns exactly one row as [`DbRow`].
    pub async fn fetch_one_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> Result<DbRow, sqlx::Error> {
        self.fetch_optional_raw(sql, args)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    /// Executes a parameterized query and returns at most one row as [`DbRow`].
    pub async fn fetch_optional_raw(
        &self,
        sql: String,
        args: DbArguments,
    ) -> Result<Option<DbRow>, sqlx::Error> {
        match (&self.inner, args) {
            #[cfg(feature = "postgres")]
            (DbInner::PgPool(pool), DbArguments::Pg(pg_args)) => {
                Ok(sqlx::query_with(AssertSqlSafe(sql), pg_args)
                    .fetch_optional(pool)
                    .await?
                    .map(DbRow::Pg))
            }
            #[cfg(feature = "postgres")]
            (DbInner::PgTx(state), DbArguments::Pg(pg_args)) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                Ok(sqlx::query_with(AssertSqlSafe(sql), pg_args)
                    .fetch_optional(conn)
                    .await?
                    .map(DbRow::Pg))
            }
            #[cfg(feature = "sqlite")]
            (DbInner::SqlitePool(pool), DbArguments::Sqlite(sq_args)) => {
                Ok(sqlx::query_with(AssertSqlSafe(sql), sq_args)
                    .fetch_optional(pool)
                    .await?
                    .map(DbRow::Sqlite))
            }
            #[cfg(feature = "sqlite")]
            (DbInner::SqliteTx(state), DbArguments::Sqlite(sq_args)) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                Ok(sqlx::query_with(AssertSqlSafe(sql), sq_args)
                    .fetch_optional(conn)
                    .await?
                    .map(DbRow::Sqlite))
            }
            #[cfg(all(feature = "postgres", feature = "sqlite"))]
            _ => Err(sqlx::Error::Protocol(
                "query arguments dialect does not match database handle".into(),
            )),
        }
    }

    /// Executes a parameterized statement and returns the number of affected rows.
    pub async fn execute_with(&self, sql: String, args: DbArguments) -> Result<u64, sqlx::Error> {
        match (&self.inner, args) {
            #[cfg(feature = "postgres")]
            (DbInner::PgPool(pool), DbArguments::Pg(pg_args)) => {
                Ok(sqlx::query_with(AssertSqlSafe(sql), pg_args)
                    .execute(pool)
                    .await?
                    .rows_affected())
            }
            #[cfg(feature = "postgres")]
            (DbInner::PgTx(state), DbArguments::Pg(pg_args)) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                Ok(sqlx::query_with(AssertSqlSafe(sql), pg_args)
                    .execute(conn)
                    .await?
                    .rows_affected())
            }
            #[cfg(feature = "sqlite")]
            (DbInner::SqlitePool(pool), DbArguments::Sqlite(sq_args)) => {
                Ok(sqlx::query_with(AssertSqlSafe(sql), sq_args)
                    .execute(pool)
                    .await?
                    .rows_affected())
            }
            #[cfg(feature = "sqlite")]
            (DbInner::SqliteTx(state), DbArguments::Sqlite(sq_args)) => {
                let mut guard = state.conn.lock().await;
                let conn = guard
                    .as_deref_mut()
                    .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
                Ok(sqlx::query_with(AssertSqlSafe(sql), sq_args)
                    .execute(conn)
                    .await?
                    .rows_affected())
            }
            #[cfg(all(feature = "postgres", feature = "sqlite"))]
            _ => Err(sqlx::Error::Protocol(
                "query arguments dialect does not match database handle".into(),
            )),
        }
    }

    /// Runs `f` inside a transaction (`BEGIN`/`BEGIN IMMEDIATE`) or a savepoint when already in one.
    pub async fn transaction<T, E, F, Fut>(&self, f: F) -> Result<T, E>
    where
        F: FnOnce(Db) -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: From<sqlx::Error>,
    {
        let counter = match &self.inner {
            #[cfg(feature = "postgres")]
            DbInner::PgPool(pool) => {
                return run_transaction(pool.begin().await?, DbInner::PgTx, f).await;
            }
            #[cfg(feature = "sqlite")]
            DbInner::SqlitePool(pool) => {
                let tx = pool.begin_with("BEGIN IMMEDIATE").await?;
                return run_transaction(tx, DbInner::SqliteTx, f).await;
            }
            #[cfg(feature = "postgres")]
            DbInner::PgTx(state) => &state.next_savepoint,
            #[cfg(feature = "sqlite")]
            DbInner::SqliteTx(state) => &state.next_savepoint,
        };

        let id = counter.fetch_add(1, Ordering::Relaxed);
        let sp = format!("dbkit_sp_{id}");
        self.execute_raw(&format!("SAVEPOINT {sp}")).await?;
        let result = f(self.clone()).await;
        if result.is_err() {
            self.execute_raw(&format!("ROLLBACK TO SAVEPOINT {sp}"))
                .await?;
        }
        self.execute_raw(&format!("RELEASE SAVEPOINT {sp}")).await?;
        result
    }
}

async fn run_transaction<DB, T, E, F, Fut>(
    tx: Transaction<'static, DB>,
    wrap: fn(Arc<TxState<DB>>) -> DbInner,
    f: F,
) -> Result<T, E>
where
    DB: Database,
    F: FnOnce(Db) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    E: From<sqlx::Error>,
{
    let state = Arc::new(TxState {
        conn: Mutex::new(Some(tx)),
        next_savepoint: AtomicU64::new(0),
    });
    let result = f(Db {
        inner: wrap(Arc::clone(&state)),
    })
    .await;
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
