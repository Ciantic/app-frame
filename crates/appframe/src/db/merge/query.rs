//! Full-record upsert: PG17+ `MERGE ... USING unnest(...)` or SQLite transactional `UPDATE`/`INSERT`.

use crate::db::Db;
use crate::db::Meta;
use crate::db::Model;
use crate::db::TableMeta;
use crate::db::batch::ColPresence;
use crate::db::batch::DbConstraintError;
use crate::db::batch::classify_db_error;
use crate::db::batch::is_array_pg_type;
use crate::db::batch::key_string;
use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::codec::Dialect;
use crate::db::codec::FromDbRow;
use crate::db::codec::SQLITE_NOW_EXPR;
use crate::db::query::render::push_identifier;
use serde::Deserialize;
use serde::Serialize;
use std::collections::HashMap;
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
    pub pg_type: &'static str,
    pub nullable: bool,
    pub is_created_at: bool,
    pub is_updated_at: bool,
    pub default_sql: Option<&'static str>,
}

/// The upsert contract of a merge input from `#[derive(DbMerge)]`.
pub trait MergeRow: crate::db::WriteGuardRow + Sized {
    type Model: Model;
    type Key: Serialize + FromDbRow + Send + Unpin;
    type Result: Serialize + FromDbRow + Send + Unpin;

    fn merge_columns() -> Vec<MergeColumnSpec>;

    fn pk_columns() -> Vec<(&'static str, &'static str)>;

    fn separate_write_guard_columns() -> Vec<(&'static str, &'static str)>;

    fn identity_columns() -> Vec<(&'static str, &'static str)>;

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

    fn bind_identity_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_pk_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_write_guard_column(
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

    /// Renders the `MERGE ... RETURNING` statement returning `MergeOutcome<P::Result>`.
    pub fn render(&self) -> Result<RenderedMerge, MergeError> {
        let meta = table_meta::<P>()?;
        let mut returning: Vec<&'static str> = meta.primary_key.to_vec();
        if let Some(version) = meta.version {
            returning.push(version);
        }
        render_merge(&self.entries, &returning, self.limits)
    }

    /// Renders the `MERGE ... RETURNING` statement returning `MergeOutcome<P::Model>`.
    pub fn render_returning(&self) -> Result<RenderedMerge, MergeError> {
        let meta = table_meta::<P>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        render_merge(&self.entries, &returning, self.limits)
    }

    /// Executes the merge batch in one transaction and returns `MergeOutcome<P::Result>` in input order.
    pub async fn execute(self, db: &Db) -> Result<Vec<MergeOutcome<P::Result>>, MergeError> {
        let meta = table_meta::<P>()?;
        let mut returning: Vec<&'static str> = meta.primary_key.to_vec();
        if let Some(version) = meta.version {
            returning.push(version);
        }
        if db.dialect().is_sqlite() {
            check_batch_preconditions(&self.entries, self.limits)?;
            return execute_sqlite_plan(db, meta, &self.entries, &returning, |row| {
                P::Result::from_db_row(row)
            })
            .await;
        }
        let rendered = render_merge(&self.entries, &returning, self.limits)?;
        let expected_keys: Vec<String> = self
            .entries
            .iter()
            .map(|e| key_string(&e.extract_key()))
            .collect();
        execute_pg_plan(db, meta, &self.entries, rendered, &expected_keys, |row| {
            let raw_action = String::decode_db(row, MERGE_ACTION_COL)?;
            let action = MergeAction::from_sql_str(&raw_action)
                .map_err(|err| sqlx::Error::Decode(Box::new(err)))?;
            let res = P::Result::from_db_row(row)?;
            let key = key_string(&P::key_from_result(&res));
            Ok((key, MergeOutcome { action, value: res }))
        })
        .await
    }

    /// Executes a single-row merge and returns its `MergeOutcome<P::Result>`.
    pub async fn execute_one(self, db: &Db) -> Result<MergeOutcome<P::Result>, MergeError> {
        let mut results = self.execute(db).await?;
        results
            .pop()
            .ok_or_else(|| MergeError::SqlError("merge_one returned no result".to_owned()))
    }

    /// Executes the merge batch and returns `MergeOutcome<P::Model>` in input order.
    pub async fn execute_returning(self, db: &Db) -> Result<Vec<MergeOutcome<P::Model>>, MergeError>
    where
        P::Model: FromDbRow + Send + Unpin,
    {
        let meta = table_meta::<P>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        if db.dialect().is_sqlite() {
            check_batch_preconditions(&self.entries, self.limits)?;
            return execute_sqlite_plan(db, meta, &self.entries, &returning, |row| {
                P::Model::from_db_row(row)
            })
            .await;
        }
        let rendered = render_merge(&self.entries, &returning, self.limits)?;
        let expected_keys: Vec<String> = self
            .entries
            .iter()
            .map(|e| key_string(&e.extract_key()))
            .collect();
        execute_pg_plan(db, meta, &self.entries, rendered, &expected_keys, |row| {
            let raw_action = String::decode_db(row, MERGE_ACTION_COL)?;
            let action = MergeAction::from_sql_str(&raw_action)
                .map_err(|err| sqlx::Error::Decode(Box::new(err)))?;
            let model = P::Model::from_db_row(row)?;
            let key = key_string(&P::key_from_model(&model));
            Ok((
                key,
                MergeOutcome {
                    action,
                    value: model,
                },
            ))
        })
        .await
    }

    /// Executes a single-row merge and returns its `MergeOutcome<P::Model>`.
    pub async fn execute_one_returning(self, db: &Db) -> Result<MergeOutcome<P::Model>, MergeError>
    where
        P::Model: FromDbRow + Send + Unpin,
    {
        let mut rows = self.execute_returning(db).await?;
        rows.pop()
            .ok_or_else(|| MergeError::SqlError("merge_one_returning returned no row".to_owned()))
    }
}

fn table_meta<P: MergeRow>() -> Result<&'static TableMeta, MergeError> {
    match P::Model::meta() {
        Meta::Table(meta) => Ok(meta),
        Meta::SubQuery(_) | Meta::Fragment(_) => Err(MergeError::NotATable),
    }
}

fn map_constraint_error(error: sqlx::Error) -> MergeError {
    match classify_db_error(&error) {
        Some(DbConstraintError::UniqueViolation(msg)) => MergeError::Conflict { detail: msg },
        Some(DbConstraintError::ForeignKeyViolation(msg)) => {
            MergeError::ForeignKeyViolation { detail: msg }
        }
        None => MergeError::Sqlx(error),
    }
}

fn build_sqlite_insert<P: MergeRow>(
    meta: &TableMeta,
    entry: &P,
    returning_cols: &[&str],
    dialect: Dialect,
) -> Result<(String, DbArguments), MergeError> {
    let pk_cols = P::pk_columns();
    let wg_cols = P::separate_write_guard_columns();
    let merge_cols = P::merge_columns();
    let presences = entry.cell_presences();

    let mut args = DbArguments::for_dialect(dialect);
    let mut dummy = Vec::new();
    let mut col_names = Vec::new();
    let mut val_exprs = Vec::new();

    entry.bind_single_pk(&mut args, &mut dummy)?;
    for (col, _) in &pk_cols {
        col_names.push(quoted(col));
        val_exprs.push("?".to_owned());
    }
    for (idx, (wg_col, _)) in wg_cols.iter().enumerate() {
        entry.bind_single_write_guard(idx, &mut args, &mut dummy)?;
        col_names.push(quoted(wg_col));
        val_exprs.push("?".to_owned());
    }
    for (col_idx, spec) in merge_cols.iter().enumerate() {
        if !presences[col_idx] {
            continue;
        }
        col_names.push(quoted(spec.name));
        if entry.bind_single_merge_cell(col_idx, &mut args, &mut dummy)? {
            val_exprs.push("?".to_owned());
        } else {
            val_exprs.push("NULL".to_owned());
        }
    }

    let conflict_cols: String = pk_cols
        .iter()
        .map(|(c, _)| quoted(c))
        .collect::<Vec<_>>()
        .join(", ");
    let ret_cols: String = returning_cols
        .iter()
        .map(|c| quoted(c))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT({}) DO NOTHING RETURNING {ret_cols}",
        quoted(meta.table),
        col_names.join(", "),
        val_exprs.join(", "),
        conflict_cols
    );
    Ok((sql, args))
}

fn build_sqlite_update<P: MergeRow>(
    meta: &TableMeta,
    entry: &P,
    returning_cols: &[&str],
    dialect: Dialect,
) -> Result<(String, DbArguments), MergeError> {
    let pk_cols = P::pk_columns();
    let wg_cols = P::separate_write_guard_columns();
    let merge_cols = P::merge_columns();
    let presences = entry.cell_presences();

    let mut args = DbArguments::for_dialect(dialect);
    let mut dummy = Vec::new();
    let mut set_clauses = Vec::new();

    if let Some(version_col) = meta.version {
        set_clauses.push(format!(
            "{} = {} + 1",
            quoted(version_col),
            quoted(version_col)
        ));
    }
    for (col_idx, spec) in merge_cols.iter().enumerate() {
        if spec.is_created_at {
            continue;
        }
        if presences[col_idx] {
            if entry.bind_single_merge_cell(col_idx, &mut args, &mut dummy)? {
                set_clauses.push(format!("{} = ?", quoted(spec.name)));
            } else {
                set_clauses.push(format!("{} = NULL", quoted(spec.name)));
            }
        } else if spec.is_updated_at {
            let def_sql = match spec.default_sql {
                None | Some("now()") => SQLITE_NOW_EXPR,
                Some(other) => other,
            };
            set_clauses.push(format!("{} = {def_sql}", quoted(spec.name)));
        }
    }
    if set_clauses.is_empty() {
        let (pk_col, _) = pk_cols[0];
        set_clauses.push(format!("{} = {}", quoted(pk_col), quoted(pk_col)));
    }

    let mut where_clauses = Vec::new();
    entry.bind_single_pk(&mut args, &mut dummy)?;
    for (col, _) in &pk_cols {
        where_clauses.push(format!("{} = ?", quoted(col)));
    }
    for (idx, (wg_col, _)) in wg_cols.iter().enumerate() {
        entry.bind_single_write_guard(idx, &mut args, &mut dummy)?;
        where_clauses.push(format!("{} = ?", quoted(wg_col)));
    }
    if let Some(version_col) = meta.version {
        if !entry.bind_single_version(&mut args, &mut dummy)? {
            return Err(MergeError::SqlError(
                "missing expected version for SQLite update".to_owned(),
            ));
        }
        where_clauses.push(format!("{} = ?", quoted(version_col)));
    }

    let ret_cols: String = returning_cols
        .iter()
        .map(|c| quoted(c))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "UPDATE {} SET {} WHERE {} RETURNING {ret_cols}",
        quoted(meta.table),
        set_clauses.join(", "),
        where_clauses.join(" AND ")
    );
    Ok((sql, args))
}

async fn execute_sqlite_plan<P, R>(
    db: &Db,
    meta: &'static TableMeta,
    entries: &[P],
    returning_cols: &[&str],
    decode_row: impl Fn(&DbRow) -> Result<R, sqlx::Error>,
) -> Result<Vec<MergeOutcome<R>>, MergeError>
where
    P: MergeRow,
{
    let id_cols = P::identity_columns();
    let dialect = db.dialect();

    db.transaction(|tx| async move {
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            if meta.version.is_some() {
                if !entry.has_version() {
                    let (sql, args) = build_sqlite_insert(meta, entry, returning_cols, dialect)?;
                    let row = tx
                        .fetch_optional_raw(sql, args)
                        .await
                        .map_err(map_constraint_error)?;
                    if let Some(row) = row {
                        out.push(MergeOutcome {
                            action: MergeAction::Inserted,
                            value: decode_row(&row)?,
                        });
                        continue;
                    }
                } else {
                    let (sql, args) = build_sqlite_update(meta, entry, returning_cols, dialect)?;
                    let row = tx
                        .fetch_optional_raw(sql, args)
                        .await
                        .map_err(map_constraint_error)?;
                    if let Some(row) = row {
                        out.push(MergeOutcome {
                            action: MergeAction::Updated,
                            value: decode_row(&row)?,
                        });
                        continue;
                    }
                }

                let detail = key_string(&entry.extract_key());
                if !meta.primary_key.is_empty() && !id_cols.is_empty() {
                    let mut select_sql = String::new();
                    for (idx, col) in meta.primary_key.iter().enumerate() {
                        if idx > 0 {
                            select_sql.push_str(", ");
                        }
                        push_identifier(&mut select_sql, col);
                    }
                    let mut args = DbArguments::for_dialect(dialect);
                    let mut dummy = Vec::new();
                    entry.bind_single_identity(&mut args, &mut dummy)?;
                    let mut where_sql = String::new();
                    for (idx, (col, _)) in id_cols.iter().enumerate() {
                        if idx > 0 {
                            where_sql.push_str(" AND ");
                        }
                        push_identifier(&mut where_sql, col);
                        where_sql.push_str(" = ?");
                    }
                    let diag_sql = format!(
                        "SELECT {select_sql} FROM {} WHERE {where_sql}",
                        quoted(meta.table)
                    );
                    if tx.fetch_optional_raw(diag_sql, args).await?.is_some() {
                        return Err(MergeError::VersionConflict { detail });
                    }
                }
                return Err(MergeError::NotFound { detail });
            }

            let (update_sql, update_args) =
                build_sqlite_update(meta, entry, returning_cols, dialect)?;
            let updated = tx
                .fetch_optional_raw(update_sql, update_args)
                .await
                .map_err(map_constraint_error)?;
            if let Some(row) = updated {
                out.push(MergeOutcome {
                    action: MergeAction::Updated,
                    value: decode_row(&row)?,
                });
                continue;
            }

            let (insert_sql, insert_args) =
                build_sqlite_insert(meta, entry, returning_cols, dialect)?;
            let inserted = tx
                .fetch_optional_raw(insert_sql, insert_args)
                .await
                .map_err(map_constraint_error)?;
            if let Some(row) = inserted {
                out.push(MergeOutcome {
                    action: MergeAction::Inserted,
                    value: decode_row(&row)?,
                });
                continue;
            }

            return Err(MergeError::NotFound {
                detail: key_string(&entry.extract_key()),
            });
        }
        Ok(out)
    })
    .await
}

async fn execute_pg_plan<P, R>(
    db: &Db,
    meta: &'static TableMeta,
    entries: &[P],
    rendered: RenderedMerge,
    expected_keys: &[String],
    decode_row: impl Fn(&DbRow) -> Result<(String, MergeOutcome<R>), sqlx::Error>,
) -> Result<Vec<MergeOutcome<R>>, MergeError>
where
    P: MergeRow,
{
    db.transaction(|tx| async move {
        let rows = tx
            .fetch_all_raw(rendered.sql, rendered.arguments)
            .await
            .map_err(map_constraint_error)?;

        let mut returned: HashMap<String, MergeOutcome<R>> = HashMap::with_capacity(rows.len());
        for row in &rows {
            let (key, outcome) = decode_row(row)?;
            returned.insert(key, outcome);
        }

        if returned.len() == expected_keys.len() {
            let mut ordered = Vec::with_capacity(expected_keys.len());
            for key in expected_keys {
                let outcome = returned.remove(key).ok_or_else(|| {
                    MergeError::SqlError(format!("merge RETURNING missing expected key {key}"))
                })?;
                ordered.push(outcome);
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
            let id_cols = P::identity_columns();
            if !missing_indices.is_empty() && !meta.primary_key.is_empty() && !id_cols.is_empty() {
                let mut select_sql = String::new();
                for (idx, col) in meta.primary_key.iter().enumerate() {
                    if idx > 0 {
                        select_sql.push_str(", ");
                    }
                    push_identifier(&mut select_sql, col);
                }
                let mut table_sql = String::new();
                push_identifier(&mut table_sql, meta.table);

                let mut args = DbArguments::for_dialect(tx.dialect());
                let mut dummy = Vec::new();
                let diag_sql = if missing_indices.len() == 1 {
                    entries[missing_indices[0]].bind_single_identity(&mut args, &mut dummy)?;
                    let mut where_sql = String::new();
                    for (idx, (col, _)) in id_cols.iter().enumerate() {
                        if idx > 0 {
                            where_sql.push_str(" AND ");
                        }
                        push_identifier(&mut where_sql, col);
                        where_sql.push_str(&format!(" = ${}", idx + 1));
                    }
                    format!("SELECT {select_sql} FROM {table_sql} WHERE {where_sql}")
                } else if id_cols.len() == 1 {
                    P::bind_identity_column(entries, 0, &mut args, &mut dummy)?;
                    let mut col_sql = String::new();
                    push_identifier(&mut col_sql, id_cols[0].0);
                    format!(
                        "SELECT {select_sql} FROM {table_sql} WHERE {col_sql} = ANY($1::{}[])",
                        id_cols[0].1
                    )
                } else {
                    let mut col_list = String::new();
                    let mut unnest_args = String::new();
                    for (idx, (col, pg_ty)) in id_cols.iter().enumerate() {
                        if idx > 0 {
                            col_list.push_str(", ");
                            unnest_args.push_str(", ");
                        }
                        push_identifier(&mut col_list, col);
                        P::bind_identity_column(entries, idx, &mut args, &mut dummy)?;
                        unnest_args.push_str(&format!("${}::{pg_ty}[]", idx + 1));
                    }
                    format!(
                        "SELECT {select_sql} FROM {table_sql} WHERE ({col_list}) IN (SELECT * \
                         FROM unnest({unnest_args}))"
                    )
                };

                let existing = tx.fetch_all_raw(diag_sql, args).await?;
                let existing_keys: HashSet<String> = existing
                    .iter()
                    .map(|row| {
                        let pk = P::Key::from_db_row(row)?;
                        Ok(key_string(&pk))
                    })
                    .collect::<Result<_, sqlx::Error>>()?;
                if missing_indices
                    .iter()
                    .any(|&idx| existing_keys.contains(&expected_keys[idx]))
                {
                    return Err(MergeError::VersionConflict {
                        detail: missing_detail,
                    });
                }
            }
        }

        Err(MergeError::NotFound {
            detail: missing_detail,
        })
    })
    .await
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

/// Renders a PostgreSQL 17+ `MERGE INTO ... USING unnest(...) ... RETURNING merge_action(), ...` statement.
pub fn render_merge<P: MergeRow>(
    entries: &[P],
    returning_cols: &[&str],
    limits: MergeLimits,
) -> Result<RenderedMerge, MergeError> {
    let meta = table_meta::<P>()?;
    check_batch_preconditions(entries, limits)?;

    let pk_cols = P::pk_columns();
    let separate_write_guards = P::separate_write_guard_columns();
    let merge_cols = P::merge_columns();
    if pk_cols.is_empty() {
        return Err(MergeError::SqlError(format!(
            "model '{}' has no primary key columns",
            meta.table
        )));
    }
    if returning_cols.is_empty() {
        return Err(MergeError::SqlError(format!(
            "model '{}' has no RETURNING columns",
            meta.table
        )));
    }

    let row_presences: Vec<Vec<bool>> = entries.iter().map(MergeRow::cell_presences).collect();
    let col_presences: Vec<ColPresence> = (0..merge_cols.len())
        .map(|col_idx| {
            let has_present = row_presences.iter().any(|r| r[col_idx]);
            let has_absent = row_presences.iter().any(|r| !r[col_idx]);
            match (has_present, has_absent) {
                (false, _) => ColPresence::AllAbsent,
                (true, false) => ColPresence::AllPresent,
                (true, true) => ColPresence::Mixed,
            }
        })
        .collect();

    let mut arguments = DbArguments::for_dialect(Dialect::default_compiled());
    let mut values = Vec::new();
    let mut placeholders = 0usize;

    let mut unnest_args = Vec::new();
    let mut values_cols = Vec::new();
    let mut on_clauses = Vec::new();
    let mut matched_guards = Vec::new();
    let mut not_matched_guards = Vec::new();
    let mut set_clauses = Vec::new();
    let mut insert_col_names = Vec::new();
    let mut insert_val_exprs = Vec::new();

    for (idx, (col, pg_ty)) in pk_cols.iter().enumerate() {
        let alias = format!("k_{idx}");
        P::bind_pk_column(entries, idx, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::{pg_ty}[]"));
        values_cols.push(quoted(&alias));
        on_clauses.push(format!("_t.{} = _v.{}", quoted(col), quoted(&alias)));
        insert_col_names.push(quoted(col));
        insert_val_exprs.push(format!("_v.{}", quoted(&alias)));
    }

    for (idx, (wg_col, wg_pg_ty)) in separate_write_guards.iter().enumerate() {
        let alias = format!("wg_{idx}");
        P::bind_write_guard_column(entries, idx, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::{wg_pg_ty}[]"));
        values_cols.push(quoted(&alias));
        matched_guards.push(format!("_t.{} = _v.{}", quoted(wg_col), quoted(&alias)));
        insert_col_names.push(quoted(wg_col));
        insert_val_exprs.push(format!("_v.{}", quoted(&alias)));
    }

    if let Some(version_col) = meta.version {
        P::bind_version_column(entries, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::int8[]"));
        values_cols.push(quoted("ver"));
        matched_guards.push(format!("_v.{} IS NOT NULL", quoted("ver")));
        matched_guards.push(format!("_t.{} = _v.{}", quoted(version_col), quoted("ver")));
        not_matched_guards.push(format!("_v.{} IS NULL", quoted("ver")));
        set_clauses.push(format!(
            "{} = _t.{} + 1",
            quoted(version_col),
            quoted(version_col)
        ));
    }

    for (col_idx, (spec, presence)) in merge_cols.iter().zip(col_presences).enumerate() {
        match presence {
            ColPresence::AllAbsent => {
                if spec.is_updated_at {
                    let def_sql = spec.default_sql.unwrap_or("now()");
                    set_clauses.push(format!("{} = {def_sql}", quoted(spec.name)));
                }
            }
            ColPresence::AllPresent => {
                let v_alias = format!("v_{col_idx}");
                P::bind_merge_column(entries, col_idx, &mut arguments, &mut values)?;
                placeholders += 1;
                let bind_ty = if is_array_pg_type(spec.pg_type) {
                    "text"
                } else {
                    spec.pg_type
                };
                unnest_args.push(format!("${placeholders}::{bind_ty}[]"));
                values_cols.push(quoted(&v_alias));
                let val_expr = if is_array_pg_type(spec.pg_type) {
                    format!("_v.{}::{}", quoted(&v_alias), spec.pg_type)
                } else {
                    format!("_v.{}", quoted(&v_alias))
                };
                insert_col_names.push(quoted(spec.name));
                insert_val_exprs.push(val_expr.clone());
                if !spec.is_created_at {
                    set_clauses.push(format!("{} = {val_expr}", quoted(spec.name)));
                }
            }
            ColPresence::Mixed => {
                let m_alias = format!("m_{col_idx}");
                let v_alias = format!("v_{col_idx}");
                let mask: Vec<bool> = row_presences.iter().map(|r| r[col_idx]).collect();
                values.push(serde_json::to_value(&mask).expect("bool slice serializes"));
                bool::bind_list_refs(mask.iter(), &mut arguments)?;
                placeholders += 1;
                unnest_args.push(format!("${placeholders}::boolean[]"));
                values_cols.push(quoted(&m_alias));

                P::bind_merge_column(entries, col_idx, &mut arguments, &mut values)?;
                placeholders += 1;
                let bind_ty = if is_array_pg_type(spec.pg_type) {
                    "text"
                } else {
                    spec.pg_type
                };
                unnest_args.push(format!("${placeholders}::{bind_ty}[]"));
                values_cols.push(quoted(&v_alias));

                let val_expr = if is_array_pg_type(spec.pg_type) {
                    format!("_v.{}::{}", quoted(&v_alias), spec.pg_type)
                } else {
                    format!("_v.{}", quoted(&v_alias))
                };
                let insert_else = spec
                    .default_sql
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("NULL::{}", spec.pg_type));
                insert_col_names.push(quoted(spec.name));
                insert_val_exprs.push(format!(
                    "CASE WHEN _v.{} THEN {val_expr} ELSE {insert_else} END",
                    quoted(&m_alias)
                ));
                if !spec.is_created_at {
                    let update_else = if spec.is_updated_at {
                        spec.default_sql.unwrap_or("now()").to_owned()
                    } else {
                        format!("_t.{}", quoted(spec.name))
                    };
                    set_clauses.push(format!(
                        "{} = CASE WHEN _v.{} THEN {val_expr} ELSE {update_else} END",
                        quoted(spec.name),
                        quoted(&m_alias)
                    ));
                }
            }
        }
    }

    if placeholders > 65535 {
        return Err(MergeError::SqlError(
            "merge exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
        ));
    }

    if set_clauses.is_empty() {
        let (pk_col, _) = pk_cols[0];
        set_clauses.push(format!("{} = _t.{}", quoted(pk_col), quoted(pk_col)));
    }

    let matched_cond = if matched_guards.is_empty() {
        String::new()
    } else {
        format!(" AND {}", matched_guards.join(" AND "))
    };
    let not_matched_cond = if not_matched_guards.is_empty() {
        String::new()
    } else {
        format!(" AND {}", not_matched_guards.join(" AND "))
    };
    let ret_cols: String = returning_cols
        .iter()
        .map(|c| format!("_t.{}", quoted(c)))
        .collect::<Vec<_>>()
        .join(", ");

    let sql = format!(
        "MERGE INTO {} AS _t USING unnest({}) AS _v({}) ON {} WHEN MATCHED{} THEN UPDATE SET {} \
         WHEN NOT MATCHED{} THEN INSERT ({}) VALUES ({}) RETURNING merge_action() AS {}, {}",
        quoted(meta.table),
        unnest_args.join(", "),
        values_cols.join(", "),
        on_clauses.join(" AND "),
        matched_cond,
        set_clauses.join(", "),
        not_matched_cond,
        insert_col_names.join(", "),
        insert_val_exprs.join(", "),
        quoted(MERGE_ACTION_COL),
        ret_cols
    );

    Ok(RenderedMerge {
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
