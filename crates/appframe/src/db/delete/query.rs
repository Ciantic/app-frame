//! Hard-deleting rows by key: PG `DELETE ... USING unnest(...)` or SQLite per-entry `DELETE ... RETURNING`.

use crate::db::Db;
use crate::db::HasDialect;
use crate::db::Meta;
use crate::db::Model;
use crate::db::TableMeta;
use crate::db::batch::key_string;
use crate::db::codec::DbArguments;
use crate::db::codec::FromDbRow;
use serde::Serialize;
use std::collections::HashSet;
use std::fmt;

/// Safety bounds applied to batch deletes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeleteLimits {
    pub max_batch_size: usize,
}

impl Default for DeleteLimits {
    fn default() -> Self {
        Self {
            max_batch_size: 1000,
        }
    }
}

/// The delete key contract of `{Model}Delete` from `#[derive(DbDelete)]`.
pub trait DeleteKey: crate::db::WriteGuardRow + Sized + Send + Sync {
    type Model: Model;
    type Key: Serialize + FromDbRow + Send + Unpin;

    fn identity_columns() -> Vec<&'static str>;

    fn write_guard_columns() -> Vec<&'static str>;

    fn write_guard_presences(&self) -> Vec<bool>;

    fn extract_key(&self) -> Self::Key;

    fn key_from_model(model: &Self::Model) -> Self::Key;

    fn bind_single_identity(
        &self,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_single_version(
        &self,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<bool, sqlx::Error>;

    fn bind_single_write_guard(
        &self,
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<bool, sqlx::Error>;
}

/// A database handle that can execute a batch of `K` inputs.
pub trait DeleteExecutor<K: DeleteKey>: Db {
    #[doc(hidden)]
    fn execute_delete<R>(
        &self,
        meta: &'static TableMeta,
        entries: &[K],
        returning_cols: &[&str],
        limits: DeleteLimits,
        result_key: fn(&R) -> String,
    ) -> impl Future<Output = Result<Vec<R>, DeleteError>> + Send
    where
        R: FromDbRow + Send;
}

/// Renders a delete batch for a SQL dialect.
pub trait DeleteDialect<K: DeleteKey> {
    type Output;

    #[doc(hidden)]
    fn render_delete(
        &self,
        entries: &[K],
        returning: &[&str],
        limits: DeleteLimits,
    ) -> Result<Self::Output, DeleteError>;
}

/// A batch of hard deletes executed in one transaction, returning `PK` or full rows in input order.
pub struct DeleteQuery<K: DeleteKey> {
    entries: Vec<K>,
    limits: DeleteLimits,
}

/// One rendered `DELETE ... RETURNING` statement of a delete batch.
#[derive(Debug)]
pub struct RenderedDelete {
    pub sql: String,
    pub arguments: DbArguments,
    /// The bound values as JSON, for assertions and logs.
    pub values: Vec<serde_json::Value>,
}

impl<K: DeleteKey> DeleteQuery<K> {
    pub fn new(entries: impl IntoIterator<Item = K>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            limits: DeleteLimits::default(),
        }
    }

    pub fn with_limits(mut self, limits: DeleteLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn render<D: HasDialect>(
        &self,
        db: &D,
    ) -> Result<<D::Dialect as DeleteDialect<K>>::Output, DeleteError>
    where
        D::Dialect: DeleteDialect<K>,
    {
        let meta = table_meta::<K>()?;
        db.dialect()
            .render_delete(&self.entries, meta.primary_key, self.limits)
    }

    pub fn render_returning<D: HasDialect>(
        &self,
        db: &D,
    ) -> Result<<D::Dialect as DeleteDialect<K>>::Output, DeleteError>
    where
        D::Dialect: DeleteDialect<K>,
    {
        let meta = table_meta::<K>()?;
        let returning: Vec<_> = meta.columns.iter().map(|c| c.name).collect();
        db.dialect()
            .render_delete(&self.entries, &returning, self.limits)
    }

    /// Executes the delete batch in one transaction and returns `K::Key` (`PK`) in input order.
    pub async fn execute(self, db: &impl DeleteExecutor<K>) -> Result<Vec<K::Key>, DeleteError> {
        let meta = table_meta::<K>()?;
        db.execute_delete(
            meta,
            &self.entries,
            meta.primary_key,
            self.limits,
            key_string,
        )
        .await
    }

    /// Executes a single-row delete and returns its `K::Key` (`PK`).
    pub async fn execute_one(self, db: &impl DeleteExecutor<K>) -> Result<K::Key, DeleteError> {
        let mut results = self.execute(db).await?;
        results
            .pop()
            .ok_or_else(|| DeleteError::SqlError("delete_one returned no result".to_owned()))
    }

    /// Executes the delete batch and returns full deleted `K::Model` rows in input order.
    pub async fn execute_returning(
        self,
        db: &impl DeleteExecutor<K>,
    ) -> Result<Vec<K::Model>, DeleteError>
    where
        K::Model: FromDbRow + Send + Unpin,
    {
        let meta = table_meta::<K>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        db.execute_delete(meta, &self.entries, &returning, self.limits, |value| {
            key_string(&K::key_from_model(value))
        })
        .await
    }

    /// Executes a single-row delete and returns the full deleted `K::Model` row.
    pub async fn execute_one_returning(
        self,
        db: &impl DeleteExecutor<K>,
    ) -> Result<K::Model, DeleteError>
    where
        K::Model: FromDbRow + Send + Unpin,
    {
        let mut rows = self.execute_returning(db).await?;
        rows.pop()
            .ok_or_else(|| DeleteError::SqlError("delete_one_returning returned no row".to_owned()))
    }
}

pub(crate) fn table_meta<K: DeleteKey>() -> Result<&'static TableMeta, DeleteError> {
    match K::Model::meta() {
        Meta::Table(meta) => Ok(meta),
        Meta::SubQuery(_) | Meta::Fragment(_) => Err(DeleteError::NotATable),
    }
}

/// Validates batch preconditions: non-empty, `max_batch_size`, and no duplicate keys.
pub fn check_batch_preconditions<K: DeleteKey>(
    entries: &[K],
    limits: DeleteLimits,
) -> Result<(), DeleteError> {
    if entries.is_empty() {
        return Err(DeleteError::EmptyBatch);
    }
    if entries.len() > limits.max_batch_size {
        return Err(DeleteError::BatchTooLarge {
            actual: entries.len(),
            max: limits.max_batch_size,
        });
    }

    let mut seen = HashSet::with_capacity(entries.len());
    for entry in entries {
        let key = key_string(&entry.extract_key());
        if !seen.insert(key.clone()) {
            return Err(DeleteError::DuplicateKey { detail: key });
        }
    }

    Ok(())
}

/// Everything a delete batch can be rejected for.
#[derive(Debug)]
pub enum DeleteError {
    EmptyBatch,
    BatchTooLarge { actual: usize, max: usize },
    DuplicateKey { detail: String },
    KeyColumns { expected: usize, actual: usize },
    VersionColumns,
    NotATable,
    NotFound { detail: String },
    VersionConflict { detail: String },
    CheckViolation { detail: String },
    NotNullViolation { detail: String },
    PermissionDenied { detail: String },
    Conflict { detail: String },
    ForeignKeyViolation { detail: String },
    SqlError(String),
    Sqlx(sqlx::Error),
}

impl fmt::Display for DeleteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeleteError::EmptyBatch => {
                formatter.write_str("delete request must contain at least one record")
            }
            DeleteError::BatchTooLarge { actual, max } => write!(
                formatter,
                "delete batch size {actual} exceeds maximum allowed {max}"
            ),
            DeleteError::DuplicateKey { detail } => {
                write!(formatter, "duplicate key in delete request: {detail}")
            }
            DeleteError::KeyColumns { expected, actual } => write!(
                formatter,
                "delete carries {actual} primary key values, the model has {expected}"
            ),
            DeleteError::VersionColumns => formatter
                .write_str("the model's version column and the key's expected version disagree"),
            DeleteError::NotATable => formatter
                .write_str("a delete batch needs a table model, not a fragment or subquery"),
            DeleteError::NotFound { detail } => {
                write!(formatter, "delete target not found: {detail}")
            }
            DeleteError::VersionConflict { detail } => {
                write!(formatter, "version conflict while deleting: {detail}")
            }
            DeleteError::CheckViolation { detail } => {
                write!(formatter, "check violation: {detail}")
            }
            DeleteError::NotNullViolation { detail } => {
                write!(formatter, "not-null violation: {detail}")
            }
            DeleteError::PermissionDenied { detail } => {
                write!(formatter, "permission denied: {detail}")
            }
            DeleteError::Conflict { detail } => write!(formatter, "delete conflict: {detail}"),
            DeleteError::ForeignKeyViolation { detail } => {
                write!(formatter, "foreign key violation: {detail}")
            }
            DeleteError::SqlError(msg) => write!(formatter, "delete SQL error: {msg}"),
            DeleteError::Sqlx(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for DeleteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DeleteError::Sqlx(error) => Some(error),
            _ => None,
        }
    }
}

crate::db::batch::impl_mutation_error!(DeleteError);
