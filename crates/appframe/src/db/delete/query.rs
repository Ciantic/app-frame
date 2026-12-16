//! Hard-deleting rows by key: single-row `DELETE` or set-based `DELETE ... USING unnest(...)` with `RETURNING`.

use crate::db::Db;
use crate::db::Meta;
use crate::db::Model;
use crate::db::TableMeta;
use crate::db::batch::PgConstraintError;
use crate::db::batch::classify_pg_error;
use crate::db::batch::key_string;
use crate::db::query::render::push_identifier;
use serde::Serialize;
use sqlx::AssertSqlSafe;
use sqlx::FromRow;
use sqlx::postgres::PgArguments;
use sqlx::postgres::PgRow;
use std::collections::HashMap;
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
    type Key: Serialize + for<'r> FromRow<'r, PgRow> + Send + Unpin;

    fn identity_columns() -> Vec<(&'static str, &'static str)>;

    fn write_guard_columns() -> Vec<(&'static str, &'static str)>;

    fn write_guard_presences(&self) -> Vec<bool>;

    fn extract_key(&self) -> Self::Key;

    fn key_from_model(model: &Self::Model) -> Self::Key;

    fn bind_single_identity(
        &self,
        args: &mut PgArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_single_version(
        &self,
        args: &mut PgArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<bool, sqlx::Error>;

    fn bind_single_write_guard(
        &self,
        col_idx: usize,
        args: &mut PgArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<bool, sqlx::Error>;

    fn bind_identity_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut PgArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_version_column(
        entries: &[Self],
        args: &mut PgArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_write_guard_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut PgArguments,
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
    pub arguments: PgArguments,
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

    /// Renders the `DELETE ... RETURNING` statement returning `K::Key` (`PK`).
    pub fn render(&self) -> Result<RenderedDelete, DeleteError> {
        let meta = table_meta::<K>()?;
        render_delete(&self.entries, meta.primary_key, self.limits)
    }

    /// Renders the `DELETE ... RETURNING` statement returning all model columns.
    pub fn render_returning(&self) -> Result<RenderedDelete, DeleteError> {
        let meta = table_meta::<K>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        render_delete(&self.entries, &returning, self.limits)
    }

    /// Executes the delete batch in one transaction and returns `K::Key` (`PK`) in input order.
    pub async fn execute(self, db: &Db) -> Result<Vec<K::Key>, DeleteError> {
        let meta = table_meta::<K>()?;
        let rendered = self.render()?;
        let expected_keys: Vec<String> = self
            .entries
            .iter()
            .map(|e| key_string(&e.extract_key()))
            .collect();
        execute_plan(db, meta, &self.entries, rendered, &expected_keys, |row| {
            let key_val = K::Key::from_row(row)?;
            let key = key_string(&key_val);
            Ok((key, key_val))
        })
        .await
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
        K::Model: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        let meta = table_meta::<K>()?;
        let rendered = self.render_returning()?;
        let expected_keys: Vec<String> = self
            .entries
            .iter()
            .map(|e| key_string(&e.extract_key()))
            .collect();
        execute_plan(db, meta, &self.entries, rendered, &expected_keys, |row| {
            let model = K::Model::from_row(row)?;
            let key = key_string(&K::key_from_model(&model));
            Ok((key, model))
        })
        .await
    }

    /// Executes a single-row delete and returns the full deleted `K::Model` row.
    pub async fn execute_one_returning(self, db: &Db) -> Result<K::Model, DeleteError>
    where
        K::Model: for<'r> FromRow<'r, PgRow> + Send + Unpin,
    {
        let mut rows = self.execute_returning(db).await?;
        rows.pop()
            .ok_or_else(|| DeleteError::SqlError("delete_one_returning returned no row".to_owned()))
    }
}

fn table_meta<K: DeleteKey>() -> Result<&'static TableMeta, DeleteError> {
    match K::Model::meta() {
        Meta::Table(meta) => Ok(meta),
        Meta::SubQuery(_) | Meta::Fragment(_) => Err(DeleteError::NotATable),
    }
}

async fn execute_plan<K, R>(
    db: &Db,
    meta: &'static TableMeta,
    entries: &[K],
    rendered: RenderedDelete,
    expected_keys: &[String],
    decode_row: impl Fn(&PgRow) -> Result<(String, R), sqlx::Error>,
) -> Result<Vec<R>, DeleteError>
where
    K: DeleteKey,
{
    db.transaction(|tx| async move {
        let rows = match sqlx::query_with(AssertSqlSafe(rendered.sql), rendered.arguments)
            .fetch_all(&tx)
            .await
        {
            Ok(rows) => rows,
            Err(error) => {
                return Err(match classify_pg_error(&error) {
                    Some(PgConstraintError::ForeignKeyViolation(msg)) => {
                        DeleteError::ForeignKeyViolation { detail: msg }
                    }
                    _ => DeleteError::Sqlx(error),
                });
            }
        };

        let mut returned: HashMap<String, R> = HashMap::with_capacity(rows.len());
        for row in &rows {
            let (key, val) = decode_row(row)?;
            returned.insert(key, val);
        }

        if returned.len() == expected_keys.len() {
            let mut ordered = Vec::with_capacity(expected_keys.len());
            for key in expected_keys {
                let val = returned.remove(key).ok_or_else(|| {
                    DeleteError::SqlError(format!("delete RETURNING missing expected key {key}"))
                })?;
                ordered.push(val);
            }
            return Ok(ordered);
        }

        let missing_indices: Vec<usize> = expected_keys
            .iter()
            .enumerate()
            .filter(|(_, key)| !returned.contains_key(key.as_str()))
            .map(|(idx, _)| idx)
            .collect();
        let missing_detail = missing_indices
            .iter()
            .map(|&idx| expected_keys[idx].as_str())
            .collect::<Vec<_>>()
            .join(", ");

        if meta.version.is_some() {
            let id_cols = K::identity_columns();
            let wg_cols = K::write_guard_columns();
            if !missing_indices.is_empty() && !meta.primary_key.is_empty() && !id_cols.is_empty() {
                let mut select_sql = String::new();
                for (idx, col) in meta.primary_key.iter().enumerate() {
                    if idx > 0 {
                        select_sql.push_str(", ");
                    }
                    select_sql.push_str("_t.");
                    push_identifier(&mut select_sql, col);
                }
                let mut table_sql = String::new();
                push_identifier(&mut table_sql, meta.table);

                let mut args = PgArguments::default();
                let mut dummy = Vec::new();
                let diag_sql = if missing_indices.len() == 1 {
                    let entry = &entries[missing_indices[0]];
                    entry.bind_single_identity(&mut args, &mut dummy)?;
                    let mut where_sql = String::new();
                    let mut ph = 0usize;
                    for (idx, (col, _)) in id_cols.iter().enumerate() {
                        if idx > 0 {
                            where_sql.push_str(" AND ");
                        }
                        ph += 1;
                        where_sql.push_str("_t.");
                        push_identifier(&mut where_sql, col);
                        where_sql.push_str(&format!(" = ${ph}"));
                    }
                    for (idx, (col, _)) in wg_cols.iter().enumerate() {
                        if entry.bind_single_write_guard(idx, &mut args, &mut dummy)? {
                            ph += 1;
                            where_sql.push_str(" AND _t.");
                            push_identifier(&mut where_sql, col);
                            where_sql.push_str(&format!(" = ${ph}"));
                        }
                    }
                    format!("SELECT {select_sql} FROM {table_sql} AS _t WHERE {where_sql}")
                } else {
                    let mut unnest_args = Vec::new();
                    let mut values_cols = Vec::new();
                    let mut join_clauses = Vec::new();
                    let mut ph = 0usize;
                    for (idx, (col, pg_ty)) in id_cols.iter().enumerate() {
                        let alias = format!("k_{idx}");
                        K::bind_identity_column(entries, idx, &mut args, &mut dummy)?;
                        ph += 1;
                        unnest_args.push(format!("${ph}::{pg_ty}[]"));
                        values_cols.push(quoted(&alias));
                        join_clauses.push(format!("_t.{} = _v.{}", quoted(col), quoted(&alias)));
                    }
                    let wg_presences: Vec<Vec<bool>> = entries
                        .iter()
                        .map(DeleteKey::write_guard_presences)
                        .collect();
                    for (idx, (col, pg_ty)) in wg_cols.iter().enumerate() {
                        let has_present = wg_presences.iter().any(|r| r[idx]);
                        if !has_present {
                            continue;
                        }
                        let has_absent = wg_presences.iter().any(|r| !r[idx]);
                        let alias = format!("wg_{idx}");
                        K::bind_write_guard_column(entries, idx, &mut args, &mut dummy)?;
                        ph += 1;
                        unnest_args.push(format!("${ph}::{pg_ty}[]"));
                        values_cols.push(quoted(&alias));
                        if has_absent {
                            join_clauses.push(format!(
                                "(_v.{} IS NULL OR _t.{} = _v.{})",
                                quoted(&alias),
                                quoted(col),
                                quoted(&alias)
                            ));
                        } else {
                            join_clauses.push(format!(
                                "_t.{} = _v.{}",
                                quoted(col),
                                quoted(&alias)
                            ));
                        }
                    }
                    format!(
                        "SELECT {select_sql} FROM {table_sql} AS _t JOIN unnest({}) AS _v({}) ON \
                         {}",
                        unnest_args.join(", "),
                        values_cols.join(", "),
                        join_clauses.join(" AND ")
                    )
                };

                let existing = sqlx::query_with(AssertSqlSafe(diag_sql), args)
                    .fetch_all(&tx)
                    .await?;
                let existing_keys: HashSet<String> = existing
                    .iter()
                    .map(|row| {
                        let pk = K::Key::from_row(row)?;
                        Ok(key_string(&pk))
                    })
                    .collect::<Result<_, sqlx::Error>>()?;
                if missing_indices
                    .iter()
                    .any(|&idx| existing_keys.contains(&expected_keys[idx]))
                {
                    return Err(DeleteError::VersionConflict {
                        detail: missing_detail,
                    });
                }
            }
        }

        Err(DeleteError::NotFound {
            detail: missing_detail,
        })
    })
    .await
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

/// Renders a single-row `DELETE ... RETURNING` or multi-row `DELETE ... USING unnest(...) RETURNING`.
pub fn render_delete<K: DeleteKey>(
    entries: &[K],
    returning_cols: &[&str],
    limits: DeleteLimits,
) -> Result<RenderedDelete, DeleteError> {
    let meta = table_meta::<K>()?;
    check_batch_preconditions(entries, limits)?;

    let id_cols = K::identity_columns();
    if id_cols.is_empty() {
        return Err(DeleteError::SqlError(format!(
            "model '{}' has no identity columns",
            meta.table
        )));
    }
    if returning_cols.is_empty() {
        return Err(DeleteError::SqlError(format!(
            "model '{}' has no RETURNING columns",
            meta.table
        )));
    }

    let mut sql = String::new();
    let mut arguments = PgArguments::default();
    let mut values = Vec::new();
    let mut placeholders = 0usize;

    if entries.len() == 1 {
        let entry = &entries[0];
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
            sql.push_str(" = $");
            sql.push_str(&placeholders.to_string());
        }

        let wg_cols = K::write_guard_columns();
        for (idx, (col, _)) in wg_cols.iter().enumerate() {
            if entry.bind_single_write_guard(idx, &mut arguments, &mut values)? {
                placeholders += 1;
                sql.push_str(" AND ");
                push_identifier(&mut sql, col);
                sql.push_str(" = $");
                sql.push_str(&placeholders.to_string());
            }
        }

        if let Some(version_col) = meta.version {
            if !entry.bind_single_version(&mut arguments, &mut values)? {
                return Err(DeleteError::VersionColumns);
            }
            placeholders += 1;
            sql.push_str(" AND ");
            push_identifier(&mut sql, version_col);
            sql.push_str(" = $");
            sql.push_str(&placeholders.to_string());
        }

        if placeholders > 65535 {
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

        return Ok(RenderedDelete {
            sql,
            arguments,
            values,
        });
    }

    let mut unnest_args = Vec::new();
    let mut values_cols = Vec::new();
    let mut where_clauses = Vec::new();

    for (idx, (col, pg_ty)) in id_cols.iter().enumerate() {
        let alias = format!("k_{idx}");
        K::bind_identity_column(entries, idx, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::{pg_ty}[]"));
        values_cols.push(quoted(&alias));
        where_clauses.push(format!("_t.{} = _v.{}", quoted(col), quoted(&alias)));
    }

    let wg_cols = K::write_guard_columns();
    if !wg_cols.is_empty() {
        let wg_presences: Vec<Vec<bool>> = entries
            .iter()
            .map(DeleteKey::write_guard_presences)
            .collect();
        for (idx, (col, pg_ty)) in wg_cols.iter().enumerate() {
            let has_present = wg_presences.iter().any(|r| r[idx]);
            if !has_present {
                continue;
            }
            let has_absent = wg_presences.iter().any(|r| !r[idx]);
            let alias = format!("wg_{idx}");
            K::bind_write_guard_column(entries, idx, &mut arguments, &mut values)?;
            placeholders += 1;
            unnest_args.push(format!("${placeholders}::{pg_ty}[]"));
            values_cols.push(quoted(&alias));
            if has_absent {
                where_clauses.push(format!(
                    "(_v.{} IS NULL OR _t.{} = _v.{})",
                    quoted(&alias),
                    quoted(col),
                    quoted(&alias)
                ));
            } else {
                where_clauses.push(format!("_t.{} = _v.{}", quoted(col), quoted(&alias)));
            }
        }
    }

    if let Some(version_col) = meta.version {
        K::bind_version_column(entries, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::int8[]"));
        values_cols.push(quoted("ver"));
        where_clauses.push(format!("_t.{} = _v.{}", quoted(version_col), quoted("ver")));
    }

    if placeholders > 65535 {
        return Err(DeleteError::SqlError(
            "delete exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
        ));
    }

    let ret_sql: String = returning_cols
        .iter()
        .map(|c| format!("_t.{}", quoted(c)))
        .collect::<Vec<_>>()
        .join(", ");

    sql.push_str("DELETE FROM ");
    push_identifier(&mut sql, meta.table);
    sql.push_str(" AS _t USING unnest(");
    sql.push_str(&unnest_args.join(", "));
    sql.push_str(") AS _v(");
    sql.push_str(&values_cols.join(", "));
    sql.push_str(") WHERE ");
    sql.push_str(&where_clauses.join(" AND "));
    sql.push_str(" RETURNING ");
    sql.push_str(&ret_sql);

    Ok(RenderedDelete {
        sql,
        arguments,
        values,
    })
}

fn quoted(ident: &str) -> String {
    let mut out = String::new();
    push_identifier(&mut out, ident);
    out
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
