//! Applying a batch of patches: PG `UPDATE ... FROM unnest(...)` or SQLite per-entry `UPDATE ... RETURNING`.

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
use serde::Serialize;
use std::collections::HashSet;
use std::fmt;

/// Safety bounds applied to batch patches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchLimits {
    pub max_batch_size: usize,
}

impl Default for PatchLimits {
    fn default() -> Self {
        Self {
            max_batch_size: 1000,
        }
    }
}

/// Metadata describing a patchable column included in `UPDATE` statements for a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchColumnSpec {
    pub name: &'static str,
    pub pg_type: &'static str,
    pub nullable: bool,
    pub is_updated_at: bool,
    pub updated_at_default_sql: Option<&'static str>,
}

/// The update contract of a patch from `#[derive(DbPatch)]`.
pub trait PatchRow: crate::db::WriteGuardRow + Sized + Send + Sync {
    type Model: Model;
    type Key: Serialize + FromDbRow + Send + Unpin;
    type Result: Serialize + FromDbRow + Send + Unpin;

    fn patch_columns() -> Vec<PatchColumnSpec>;

    fn identity_columns() -> Vec<(&'static str, &'static str)>;

    fn write_guard_columns() -> Vec<(&'static str, &'static str)>;

    fn write_guard_presences(&self) -> Vec<bool>;

    fn extract_key(&self) -> Self::Key;

    fn key_from_result(result: &Self::Result) -> Self::Key;

    fn key_from_model(model: &Self::Model) -> Self::Key;

    fn cell_presences(&self) -> Vec<bool>;

    fn has_invalid_null(&self) -> Option<&'static str>;

    fn bind_single_cell(
        &self,
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<bool, sqlx::Error>;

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

    fn bind_patch_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;
}

/// A batch of patches executed in one transaction, returning `PK`/`PKV` or full rows in input order.
pub struct PatchQuery<P: PatchRow> {
    entries: Vec<P>,
    limits: PatchLimits,
}

/// One rendered `UPDATE ... RETURNING` statement of a patch batch.
#[derive(Debug)]
pub struct RenderedPatch {
    pub sql: String,
    pub arguments: DbArguments,
    /// The bound values as JSON, for assertions and logs.
    pub values: Vec<serde_json::Value>,
}

impl<P: PatchRow> PatchQuery<P> {
    pub fn new(entries: impl IntoIterator<Item = P>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            limits: PatchLimits::default(),
        }
    }

    pub fn with_limits(mut self, limits: PatchLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn render(&self) -> Result<RenderedPatch, PatchError> {
        self.render_for(Dialect::default_compiled())
    }

    pub fn render_for(&self, dialect: Dialect) -> Result<RenderedPatch, PatchError> {
        Self::single(self.plan_for(dialect)?)
    }

    pub fn plan_for(&self, dialect: Dialect) -> Result<Vec<RenderedPatch>, PatchError> {
        let meta = table_meta::<P>()?;
        let mut returning = meta.primary_key.to_vec();
        if let Some(version) = meta.version {
            returning.push(version);
        }
        self.plan(dialect, &returning)
    }

    pub fn render_returning(&self) -> Result<RenderedPatch, PatchError> {
        self.render_returning_for(Dialect::default_compiled())
    }

    pub fn render_returning_for(&self, dialect: Dialect) -> Result<RenderedPatch, PatchError> {
        Self::single(self.plan_returning_for(dialect)?)
    }

    pub fn plan_returning_for(&self, dialect: Dialect) -> Result<Vec<RenderedPatch>, PatchError> {
        let meta = table_meta::<P>()?;
        let returning: Vec<_> = meta.columns.iter().map(|c| c.name).collect();
        self.plan(dialect, &returning)
    }

    fn single(mut steps: Vec<RenderedPatch>) -> Result<RenderedPatch, PatchError> {
        if steps.len() != 1 {
            return Err(PatchError::SqlError(
                "multi-statement patch needs plan_for".into(),
            ));
        }
        Ok(steps.remove(0))
    }

    fn plan(&self, dialect: Dialect, returning: &[&str]) -> Result<Vec<RenderedPatch>, PatchError> {
        match dialect {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => Ok(vec![crate::db::postgres::patch::render(
                &self.entries,
                returning,
                self.limits,
            )?]),
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => {
                crate::db::sqlite::patch::plan(&self.entries, returning, self.limits)
            }
        }
    }

    /// Executes the patch batch in one transaction and returns `P::Result` in input order.
    pub async fn execute(self, db: &impl Db) -> Result<Vec<P::Result>, PatchError> {
        let meta = table_meta::<P>()?;
        let mut returning: Vec<&'static str> = meta.primary_key.to_vec();
        if let Some(version) = meta.version {
            returning.push(version);
        }
        match db.as_backend() {
            #[cfg(feature = "sqlite")]
            crate::db::pool::BackendRef::Sqlite(sq) => {
                check_batch_preconditions(&self.entries, self.limits)?;
                crate::db::sqlite::patch::execute(sq, meta, &self.entries, &returning, |row| {
                    P::Result::from_db_row(row)
                })
                .await
            }
            #[cfg(feature = "postgres")]
            crate::db::pool::BackendRef::Postgres(pg) => {
                let rendered =
                    crate::db::postgres::patch::render(&self.entries, &returning, self.limits)?;
                let expected_keys: Vec<String> = self
                    .entries
                    .iter()
                    .map(|e| key_string(&e.extract_key()))
                    .collect();
                crate::db::postgres::patch::execute(
                    pg,
                    meta,
                    &self.entries,
                    rendered,
                    &expected_keys,
                    |row| {
                        let res = P::Result::from_db_row(row)?;
                        let key = key_string(&P::key_from_result(&res));
                        Ok((key, res))
                    },
                )
                .await
            }
        }
    }

    /// Executes a single-row patch and returns its `P::Result`.
    pub async fn execute_one(self, db: &impl Db) -> Result<P::Result, PatchError> {
        let mut results = self.execute(db).await?;
        results
            .pop()
            .ok_or_else(|| PatchError::SqlError("patch_one returned no result".to_owned()))
    }

    /// Executes the patch batch and returns full `P::Model` rows in input order.
    pub async fn execute_returning(self, db: &impl Db) -> Result<Vec<P::Model>, PatchError>
    where
        P::Model: FromDbRow + Send + Unpin,
    {
        let meta = table_meta::<P>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        match db.as_backend() {
            #[cfg(feature = "sqlite")]
            crate::db::pool::BackendRef::Sqlite(sq) => {
                check_batch_preconditions(&self.entries, self.limits)?;
                crate::db::sqlite::patch::execute(sq, meta, &self.entries, &returning, |row| {
                    P::Model::from_db_row(row)
                })
                .await
            }
            #[cfg(feature = "postgres")]
            crate::db::pool::BackendRef::Postgres(pg) => {
                let rendered =
                    crate::db::postgres::patch::render(&self.entries, &returning, self.limits)?;
                let expected_keys: Vec<String> = self
                    .entries
                    .iter()
                    .map(|e| key_string(&e.extract_key()))
                    .collect();
                crate::db::postgres::patch::execute(
                    pg,
                    meta,
                    &self.entries,
                    rendered,
                    &expected_keys,
                    |row| {
                        let model = P::Model::from_db_row(row)?;
                        let key = key_string(&P::key_from_model(&model));
                        Ok((key, model))
                    },
                )
                .await
            }
        }
    }

    /// Executes a single-row patch and returns the full updated `P::Model` row.
    pub async fn execute_one_returning(self, db: &impl Db) -> Result<P::Model, PatchError>
    where
        P::Model: FromDbRow + Send + Unpin,
    {
        let mut rows = self.execute_returning(db).await?;
        rows.pop()
            .ok_or_else(|| PatchError::SqlError("patch_one_returning returned no row".to_owned()))
    }
}

pub(crate) fn table_meta<P: PatchRow>() -> Result<&'static TableMeta, PatchError> {
    match P::Model::meta() {
        Meta::Table(meta) => Ok(meta),
        Meta::SubQuery(_) | Meta::Fragment(_) => Err(PatchError::NotATable),
    }
}

pub(crate) fn map_constraint_error(error: sqlx::Error) -> PatchError {
    match classify_db_error(&error) {
        Some(DbConstraintError::UniqueViolation(msg)) => PatchError::Conflict { detail: msg },
        Some(DbConstraintError::ForeignKeyViolation(msg)) => {
            PatchError::ForeignKeyViolation { detail: msg }
        }
        None => PatchError::Sqlx(error),
    }
}

/// Validates batch preconditions: non-empty, `max_batch_size`, no duplicate keys, non-empty patches, valid nulls.
pub fn check_batch_preconditions<P: PatchRow>(
    entries: &[P],
    limits: PatchLimits,
) -> Result<(), PatchError> {
    if entries.is_empty() {
        return Err(PatchError::EmptyBatch);
    }
    if entries.len() > limits.max_batch_size {
        return Err(PatchError::BatchTooLarge {
            actual: entries.len(),
            max: limits.max_batch_size,
        });
    }

    let mut seen = HashSet::with_capacity(entries.len());
    for entry in entries {
        if let Some(column) = entry.has_invalid_null() {
            return Err(PatchError::NullForNonNullable { column });
        }
        let key = key_string(&entry.extract_key());
        if !seen.insert(key.clone()) {
            return Err(PatchError::DuplicateKey { detail: key });
        }
        if !entry.cell_presences().into_iter().any(|present| present) {
            return Err(PatchError::EmptyPatch { detail: key });
        }
    }

    Ok(())
}

/// Everything a patch batch can be rejected for.
#[derive(Debug)]
pub enum PatchError {
    EmptyBatch,
    BatchTooLarge { actual: usize, max: usize },
    DuplicateKey { detail: String },
    EmptyPatch { detail: String },
    NullForNonNullable { column: &'static str },
    KeyColumns { expected: usize, actual: usize },
    VersionColumns,
    NotATable,
    NotFound { detail: String },
    VersionConflict { detail: String },
    Conflict { detail: String },
    ForeignKeyViolation { detail: String },
    SqlError(String),
    Sqlx(sqlx::Error),
}

impl fmt::Display for PatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PatchError::EmptyBatch => {
                formatter.write_str("patch request must contain at least one record")
            }
            PatchError::BatchTooLarge { actual, max } => write!(
                formatter,
                "patch batch size {actual} exceeds maximum allowed {max}"
            ),
            PatchError::DuplicateKey { detail } => {
                write!(formatter, "duplicate key in patch request: {detail}")
            }
            PatchError::EmptyPatch { detail } => {
                write!(formatter, "patch entry for {detail} changes no column")
            }
            PatchError::NullForNonNullable { column } => {
                write!(formatter, "non-nullable column `{column}` cannot be null")
            }
            PatchError::KeyColumns { expected, actual } => write!(
                formatter,
                "patch carries {actual} primary key values, the model has {expected}"
            ),
            PatchError::VersionColumns => formatter
                .write_str("the model's version column and the patch's expected version disagree"),
            PatchError::NotATable => {
                formatter.write_str("a patch batch needs a table model, not a fragment or subquery")
            }
            PatchError::NotFound { detail } => {
                write!(formatter, "patch target not found: {detail}")
            }
            PatchError::VersionConflict { detail } => {
                write!(formatter, "version conflict while patching: {detail}")
            }
            PatchError::Conflict { detail } => write!(formatter, "patch conflict: {detail}"),
            PatchError::ForeignKeyViolation { detail } => {
                write!(formatter, "foreign key violation: {detail}")
            }
            PatchError::SqlError(msg) => write!(formatter, "patch SQL error: {msg}"),
            PatchError::Sqlx(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for PatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PatchError::Sqlx(error) => Some(error),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for PatchError {
    fn from(error: sqlx::Error) -> Self {
        PatchError::Sqlx(error)
    }
}
