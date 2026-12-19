//! Hard-deleting rows by key: PG `DELETE ... USING unnest(...)` or SQLite per-entry `DELETE ... RETURNING`.

use crate::db::Db;
use crate::db::Dialect;
use crate::db::Meta;
use crate::db::Model;
use crate::db::TableMeta;
use crate::db::batch::DbConstraintError;
use crate::db::batch::classify_db_error;
use crate::db::batch::key_string;
use crate::db::codec::DbArguments;
use crate::db::codec::FromDbRow;
use crate::db::query::render::push_identifier;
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
pub trait DeleteKey: crate::db::WriteGuardRow + Sized {
    type Model: Model;
    type Key: Serialize + FromDbRow + Send + Unpin;

    fn identity_columns() -> Vec<(&'static str, &'static str)>;

    fn write_guard_columns() -> Vec<(&'static str, &'static str)>;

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

    fn bind_identity_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_version_column(
        entries: &[Self],
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_write_guard_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;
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

    pub fn render(&self) -> Result<RenderedDelete, DeleteError> {
        self.render_for(Dialect::default_compiled())
    }

    pub fn render_for(&self, dialect: Dialect) -> Result<RenderedDelete, DeleteError> {
        Self::single(self.plan_for(dialect)?)
    }

    pub fn plan_for(&self, dialect: Dialect) -> Result<Vec<RenderedDelete>, DeleteError> {
        let meta = table_meta::<K>()?;
        self.plan(dialect, meta.primary_key)
    }

    pub fn render_returning(&self) -> Result<RenderedDelete, DeleteError> {
        self.render_returning_for(Dialect::default_compiled())
    }

    pub fn render_returning_for(&self, dialect: Dialect) -> Result<RenderedDelete, DeleteError> {
        Self::single(self.plan_returning_for(dialect)?)
    }

    pub fn plan_returning_for(&self, dialect: Dialect) -> Result<Vec<RenderedDelete>, DeleteError> {
        let meta = table_meta::<K>()?;
        let returning: Vec<_> = meta.columns.iter().map(|c| c.name).collect();
        self.plan(dialect, &returning)
    }

    fn single(mut steps: Vec<RenderedDelete>) -> Result<RenderedDelete, DeleteError> {
        if steps.len() != 1 {
            return Err(DeleteError::SqlError(
                "multi-statement delete needs plan_for".into(),
            ));
        }
        Ok(steps.remove(0))
    }

    fn plan(
        &self,
        dialect: Dialect,
        returning: &[&str],
    ) -> Result<Vec<RenderedDelete>, DeleteError> {
        match dialect {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => Ok(vec![crate::db::postgres::delete::render(
                &self.entries,
                returning,
                self.limits,
            )?]),
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => {
                let meta = table_meta::<K>()?;
                check_batch_preconditions(&self.entries, self.limits)?;
                self.entries
                    .iter()
                    .map(|entry| render_single_entry(meta, entry, returning, dialect))
                    .collect()
            }
        }
    }

    /// Executes the delete batch in one transaction and returns `K::Key` (`PK`) in input order.
    pub async fn execute(self, db: &Db) -> Result<Vec<K::Key>, DeleteError> {
        let meta = table_meta::<K>()?;
        match db.dialect() {
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => {
                check_batch_preconditions(&self.entries, self.limits)?;
                crate::db::sqlite::delete::execute(
                    db,
                    meta,
                    &self.entries,
                    meta.primary_key,
                    |row| K::Key::from_db_row(row),
                )
                .await
            }
            #[cfg(feature = "postgres")]
            Dialect::Postgres => {
                let rendered = crate::db::postgres::delete::render(
                    &self.entries,
                    meta.primary_key,
                    self.limits,
                )?;
                let expected_keys: Vec<String> = self
                    .entries
                    .iter()
                    .map(|e| key_string(&e.extract_key()))
                    .collect();
                crate::db::postgres::delete::execute(
                    db,
                    meta,
                    &self.entries,
                    rendered,
                    &expected_keys,
                    |row| {
                        let key_val = K::Key::from_db_row(row)?;
                        let key = key_string(&key_val);
                        Ok((key, key_val))
                    },
                )
                .await
            }
        }
    }

    /// Executes a single-row delete and returns its `K::Key` (`PK`).
    pub async fn execute_one(self, db: &Db) -> Result<K::Key, DeleteError> {
        let mut results = self.execute(db).await?;
        results
            .pop()
            .ok_or_else(|| DeleteError::SqlError("delete_one returned no result".to_owned()))
    }

    /// Executes the delete batch and returns full deleted `K::Model` rows in input order.
    pub async fn execute_returning(self, db: &Db) -> Result<Vec<K::Model>, DeleteError>
    where
        K::Model: FromDbRow + Send + Unpin,
    {
        let meta = table_meta::<K>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        match db.dialect() {
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => {
                check_batch_preconditions(&self.entries, self.limits)?;
                crate::db::sqlite::delete::execute(db, meta, &self.entries, &returning, |row| {
                    K::Model::from_db_row(row)
                })
                .await
            }
            #[cfg(feature = "postgres")]
            Dialect::Postgres => {
                let rendered =
                    crate::db::postgres::delete::render(&self.entries, &returning, self.limits)?;
                let expected_keys: Vec<String> = self
                    .entries
                    .iter()
                    .map(|e| key_string(&e.extract_key()))
                    .collect();
                crate::db::postgres::delete::execute(
                    db,
                    meta,
                    &self.entries,
                    rendered,
                    &expected_keys,
                    |row| {
                        let model = K::Model::from_db_row(row)?;
                        let key = key_string(&K::key_from_model(&model));
                        Ok((key, model))
                    },
                )
                .await
            }
        }
    }

    /// Executes a single-row delete and returns the full deleted `K::Model` row.
    pub async fn execute_one_returning(self, db: &Db) -> Result<K::Model, DeleteError>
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

pub(crate) fn map_constraint_error(error: sqlx::Error) -> DeleteError {
    match classify_db_error(&error) {
        Some(DbConstraintError::ForeignKeyViolation(msg)) => {
            DeleteError::ForeignKeyViolation { detail: msg }
        }
        _ => DeleteError::Sqlx(error),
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

pub(crate) fn render_single_entry<K: DeleteKey>(
    meta: &TableMeta,
    entry: &K,
    returning_cols: &[&str],
    dialect: Dialect,
) -> Result<RenderedDelete, DeleteError> {
    let id_cols = K::identity_columns();
    let sqlite = dialect.is_sqlite();
    let mut sql = String::new();
    let mut arguments = DbArguments::for_dialect(dialect);
    let mut values = Vec::new();
    let mut placeholders = 0usize;

    sql.push_str("DELETE FROM ");
    push_identifier(&mut sql, meta.table);
    sql.push_str(" WHERE ");

    let before_id = values.len();
    entry.bind_single_identity(&mut arguments, &mut values)?;
    let bound_ids = values.len() - before_id;
    if bound_ids != id_cols.len() {
        return Err(DeleteError::KeyColumns {
            expected: id_cols.len(),
            actual: bound_ids,
        });
    }

    for (idx, (col, _)) in id_cols.iter().enumerate() {
        if idx > 0 {
            sql.push_str(" AND ");
        }
        placeholders += 1;
        push_identifier(&mut sql, col);
        if sqlite {
            sql.push_str(" = ?");
        } else {
            sql.push_str(" = $");
            sql.push_str(&placeholders.to_string());
        }
    }

    let wg_cols = K::write_guard_columns();
    for (idx, (col, _)) in wg_cols.iter().enumerate() {
        if entry.bind_single_write_guard(idx, &mut arguments, &mut values)? {
            placeholders += 1;
            sql.push_str(" AND ");
            push_identifier(&mut sql, col);
            if sqlite {
                sql.push_str(" = ?");
            } else {
                sql.push_str(" = $");
                sql.push_str(&placeholders.to_string());
            }
        }
    }

    if let Some(version_col) = meta.version {
        if !entry.bind_single_version(&mut arguments, &mut values)? {
            return Err(DeleteError::VersionColumns);
        }
        placeholders += 1;
        sql.push_str(" AND ");
        push_identifier(&mut sql, version_col);
        if sqlite {
            sql.push_str(" = ?");
        } else {
            sql.push_str(" = $");
            sql.push_str(&placeholders.to_string());
        }
    }

    if !sqlite && placeholders > 65535 {
        return Err(DeleteError::SqlError(
            "delete exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
        ));
    }

    sql.push_str(" RETURNING ");
    for (idx, col) in returning_cols.iter().enumerate() {
        if idx > 0 {
            sql.push_str(", ");
        }
        push_identifier(&mut sql, col);
    }

    Ok(RenderedDelete {
        sql,
        arguments,
        values,
    })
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

impl From<sqlx::Error> for DeleteError {
    fn from(error: sqlx::Error) -> Self {
        DeleteError::Sqlx(error)
    }
}
