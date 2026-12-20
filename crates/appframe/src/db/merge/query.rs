//! Full-record upsert: PG17+ `MERGE ... USING unnest(...)` or SQLite transactional `UPDATE`/`INSERT`.

use crate::db::Db;
use crate::db::Dialect;
use crate::db::DialectSql;
use crate::db::Meta;
use crate::db::Model;
use crate::db::TableMeta;
use crate::db::batch::DbConstraintError;
use crate::db::batch::classify_db_error;
use crate::db::batch::key_string;
use crate::db::codec::DbArguments;
use crate::db::codec::FromDbRow;
use crate::db::codec::ValueKind;
use serde::Deserialize;
use serde::Serialize;
use std::collections::HashSet;
use std::fmt;

/// Synthetic column alias used for `merge_action()` in `MERGE ... RETURNING`.
pub const MERGE_ACTION_COL: &str = "_merge_action";

/// Action reported by `MERGE` / upsert for each merged row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MergeAction {
    Inserted,
    Updated,
}

impl MergeAction {
    pub fn from_sql_str(raw: &str) -> Result<Self, MergeError> {
        match raw {
            "INSERT" => Ok(MergeAction::Inserted),
            "UPDATE" => Ok(MergeAction::Updated),
            other => Err(MergeError::SqlError(format!(
                "unexpected PostgreSQL merge_action() value `{other}`"
            ))),
        }
    }
}

/// Per-row outcome of a `MERGE` statement paired with `PK`/`PKV` or full `Model`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeOutcome<T> {
    pub action: MergeAction,
    pub value: T,
}

/// Safety bounds applied to batch merges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeLimits {
    pub max_batch_size: usize,
}

impl Default for MergeLimits {
    fn default() -> Self {
        Self {
            max_batch_size: 1000,
        }
    }
}

/// Metadata describing a non-key, non-write-guard, non-version column included in `MERGE` statements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeColumnSpec {
    pub name: &'static str,
    pub value_kind: ValueKind,
    pub sql_type: DialectSql,
    pub nullable: bool,
    pub is_created_at: bool,
    pub is_updated_at: bool,
    pub default_sql: Option<DialectSql>,
}

/// The upsert contract of a merge input from `#[derive(DbMerge)]`.
pub trait MergeRow: crate::db::WriteGuardRow + Sized + Send + Sync {
    type Model: Model;
    type Key: Serialize + FromDbRow + Send + Unpin;
    type Result: Serialize + FromDbRow + Send + Unpin;

    fn merge_columns() -> Vec<MergeColumnSpec>;

    fn pk_columns() -> Vec<&'static str>;

    fn separate_write_guard_columns() -> Vec<&'static str>;

    fn identity_columns() -> Vec<&'static str>;

    fn extract_key(&self) -> Self::Key;

    fn key_from_result(result: &Self::Result) -> Self::Key;

    fn key_from_model(model: &Self::Model) -> Self::Key;

    fn cell_presences(&self) -> Vec<bool>;

    fn has_invalid_null(&self) -> Option<&'static str>;

    fn has_version(&self) -> bool;

    fn bind_single_pk(
        &self,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_single_write_guard(
        &self,
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_single_version(
        &self,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<bool, sqlx::Error>;

    fn bind_single_merge_cell(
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

    #[cfg(feature = "postgres")]
    fn bind_identity_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    #[cfg(feature = "postgres")]
    fn bind_pk_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    #[cfg(feature = "postgres")]
    fn bind_write_guard_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    #[cfg(feature = "postgres")]
    fn bind_version_column(
        entries: &[Self],
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    #[cfg(feature = "postgres")]
    fn bind_merge_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;
}

/// A batch of full-record upserts executed atomically.
pub struct MergeQuery<P: MergeRow> {
    entries: Vec<P>,
    limits: MergeLimits,
}

/// One rendered `MERGE ... RETURNING merge_action(), ...` statement.
#[derive(Debug)]
pub struct RenderedMerge {
    pub sql: String,
    pub arguments: DbArguments,
    /// The bound values as JSON, for assertions and logs.
    pub values: Vec<serde_json::Value>,
}

#[derive(Debug)]
pub enum MergeStep {
    #[cfg(feature = "postgres")]
    Merge(RenderedMerge),
    #[cfg(feature = "sqlite")]
    Insert(RenderedMerge),
    #[cfg(feature = "sqlite")]
    Update(RenderedMerge),
    #[cfg(feature = "sqlite")]
    UpdateOrInsert {
        update: RenderedMerge,
        insert: RenderedMerge,
    },
}

impl<P: MergeRow> MergeQuery<P> {
    pub fn new(entries: impl IntoIterator<Item = P>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            limits: MergeLimits::default(),
        }
    }

    pub fn with_limits(mut self, limits: MergeLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn render(&self) -> Result<RenderedMerge, MergeError> {
        self.render_for(Dialect::default_compiled())
    }

    pub fn render_for(&self, dialect: Dialect) -> Result<RenderedMerge, MergeError> {
        Self::single(self.plan_for(dialect)?)
    }

    pub fn plan_for(&self, dialect: Dialect) -> Result<Vec<MergeStep>, MergeError> {
        let meta = table_meta::<P>()?;
        let mut returning = meta.primary_key.to_vec();
        if let Some(version) = meta.version {
            returning.push(version);
        }
        self.plan(dialect, &returning)
    }

    pub fn render_returning(&self) -> Result<RenderedMerge, MergeError> {
        self.render_returning_for(Dialect::default_compiled())
    }

    pub fn render_returning_for(&self, dialect: Dialect) -> Result<RenderedMerge, MergeError> {
        Self::single(self.plan_returning_for(dialect)?)
    }

    pub fn plan_returning_for(&self, dialect: Dialect) -> Result<Vec<MergeStep>, MergeError> {
        let meta = table_meta::<P>()?;
        let returning: Vec<_> = meta.columns.iter().map(|c| c.name).collect();
        self.plan(dialect, &returning)
    }

    fn single(mut steps: Vec<MergeStep>) -> Result<RenderedMerge, MergeError> {
        if steps.len() != 1 {
            return Err(MergeError::SqlError(
                "multi-statement merge needs plan_for".into(),
            ));
        }
        match steps.remove(0) {
            #[cfg(feature = "postgres")]
            MergeStep::Merge(stmt) => Ok(stmt),
            #[cfg(feature = "sqlite")]
            MergeStep::Insert(stmt) | MergeStep::Update(stmt) => Ok(stmt),
            #[cfg(feature = "sqlite")]
            MergeStep::UpdateOrInsert { .. } => Err(MergeError::SqlError(
                "conditional merge needs plan_for".into(),
            )),
        }
    }

    fn plan(&self, dialect: Dialect, returning: &[&str]) -> Result<Vec<MergeStep>, MergeError> {
        dispatch_dialect!(dialect, merge::plan(&self.entries, returning, self.limits))
    }

    /// Executes the merge batch in one transaction and returns `MergeOutcome<P::Result>` in input order.
    pub async fn execute(self, db: &impl Db) -> Result<Vec<MergeOutcome<P::Result>>, MergeError> {
        let meta = table_meta::<P>()?;
        let mut returning: Vec<&'static str> = meta.primary_key.to_vec();
        if let Some(version) = meta.version {
            returning.push(version);
        }
        dispatch_backend!(
            db,
            merge::execute(meta, &self.entries, &returning, self.limits, |value| {
                key_string(&P::key_from_result(value))
            })
        )
    }

    /// Executes a single-row merge and returns its `MergeOutcome<P::Result>`.
    pub async fn execute_one(self, db: &impl Db) -> Result<MergeOutcome<P::Result>, MergeError> {
        let mut results = self.execute(db).await?;
        results
            .pop()
            .ok_or_else(|| MergeError::SqlError("merge_one returned no result".to_owned()))
    }

    /// Executes the merge batch and returns `MergeOutcome<P::Model>` in input order.
    pub async fn execute_returning(
        self,
        db: &impl Db,
    ) -> Result<Vec<MergeOutcome<P::Model>>, MergeError>
    where
        P::Model: FromDbRow + Send + Unpin,
    {
        let meta = table_meta::<P>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        dispatch_backend!(
            db,
            merge::execute(meta, &self.entries, &returning, self.limits, |value| {
                key_string(&P::key_from_model(value))
            })
        )
    }

    /// Executes a single-row merge and returns its `MergeOutcome<P::Model>`.
    pub async fn execute_one_returning(
        self,
        db: &impl Db,
    ) -> Result<MergeOutcome<P::Model>, MergeError>
    where
        P::Model: FromDbRow + Send + Unpin,
    {
        let mut rows = self.execute_returning(db).await?;
        rows.pop()
            .ok_or_else(|| MergeError::SqlError("merge_one_returning returned no row".to_owned()))
    }
}

pub(crate) fn table_meta<P: MergeRow>() -> Result<&'static TableMeta, MergeError> {
    match P::Model::meta() {
        Meta::Table(meta) => Ok(meta),
        Meta::SubQuery(_) | Meta::Fragment(_) => Err(MergeError::NotATable),
    }
}

pub(crate) fn map_constraint_error(error: sqlx::Error) -> MergeError {
    match classify_db_error(&error) {
        Some(DbConstraintError::UniqueViolation(msg)) => MergeError::Conflict { detail: msg },
        Some(DbConstraintError::ForeignKeyViolation(msg)) => {
            MergeError::ForeignKeyViolation { detail: msg }
        }
        None => MergeError::Sqlx(error),
    }
}

/// Validates batch preconditions: non-empty, `max_batch_size`, no duplicate keys, valid nulls.
pub fn check_batch_preconditions<P: MergeRow>(
    entries: &[P],
    limits: MergeLimits,
) -> Result<(), MergeError> {
    if entries.is_empty() {
        return Err(MergeError::EmptyBatch);
    }
    if entries.len() > limits.max_batch_size {
        return Err(MergeError::BatchTooLarge {
            actual: entries.len(),
            max: limits.max_batch_size,
        });
    }

    let mut seen = HashSet::with_capacity(entries.len());
    for entry in entries {
        if let Some(column) = entry.has_invalid_null() {
            return Err(MergeError::NullForNonNullable { column });
        }
        let key = key_string(&entry.extract_key());
        if !seen.insert(key.clone()) {
            return Err(MergeError::DuplicateKey { detail: key });
        }
    }

    Ok(())
}

/// Everything a merge batch can be rejected for.
#[derive(Debug)]
pub enum MergeError {
    EmptyBatch,
    BatchTooLarge { actual: usize, max: usize },
    DuplicateKey { detail: String },
    NullForNonNullable { column: &'static str },
    NotFound { detail: String },
    VersionConflict { detail: String },
    Conflict { detail: String },
    ForeignKeyViolation { detail: String },
    NotATable,
    SqlError(String),
    Sqlx(sqlx::Error),
}

impl fmt::Display for MergeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeError::EmptyBatch => {
                formatter.write_str("merge request must contain at least one record")
            }
            MergeError::BatchTooLarge { actual, max } => write!(
                formatter,
                "merge batch size {actual} exceeds maximum allowed {max}"
            ),
            MergeError::DuplicateKey { detail } => {
                write!(formatter, "duplicate key in merge request: {detail}")
            }
            MergeError::NullForNonNullable { column } => {
                write!(formatter, "non-nullable column `{column}` cannot be null")
            }
            MergeError::NotFound { detail } => {
                write!(formatter, "merge target not found: {detail}")
            }
            MergeError::VersionConflict { detail } => {
                write!(formatter, "version conflict while merging: {detail}")
            }
            MergeError::Conflict { detail } => write!(formatter, "merge conflict: {detail}"),
            MergeError::ForeignKeyViolation { detail } => {
                write!(formatter, "foreign key violation: {detail}")
            }
            MergeError::NotATable => {
                formatter.write_str("a merge batch needs a table model, not a fragment or subquery")
            }
            MergeError::SqlError(msg) => write!(formatter, "merge SQL error: {msg}"),
            MergeError::Sqlx(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for MergeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MergeError::Sqlx(error) => Some(error),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for MergeError {
    fn from(error: sqlx::Error) -> Self {
        MergeError::Sqlx(error)
    }
}
