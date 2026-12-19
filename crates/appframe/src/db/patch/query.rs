//! Applying a batch of patches: PG `UPDATE ... FROM unnest(...)` or SQLite per-entry `UPDATE ... RETURNING`.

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
use crate::db::codec::DbRow;
use crate::db::codec::Dialect;
use crate::db::codec::FromDbRow;
use crate::db::codec::SQLITE_NOW_EXPR;
use crate::db::query::render::push_identifier;
use serde::Serialize;
use std::collections::HashMap;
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
pub trait PatchRow: crate::db::WriteGuardRow + Sized {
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

    /// Renders the `UPDATE ... RETURNING` statement returning `P::Result` (`PKV` or `PK`).
    pub fn render(&self) -> Result<RenderedPatch, PatchError> {
        self.render_for(Dialect::default_compiled())
    }

    /// Renders the `UPDATE ... RETURNING` statement for `dialect`.
    pub fn render_for(&self, dialect: Dialect) -> Result<RenderedPatch, PatchError> {
        let meta = table_meta::<P>()?;
        let mut returning: Vec<&'static str> = meta.primary_key.to_vec();
        if let Some(version) = meta.version {
            returning.push(version);
        }
        if dialect.is_sqlite() {
            check_batch_preconditions(&self.entries, self.limits)?;
            if self.entries.len() != 1 {
                return Err(PatchError::SqlError(
                    "SQLite renders multi-row patches as one statement per entry".to_owned(),
                ));
            }
            render_single_entry(meta, &self.entries[0], &returning, dialect)
        } else {
            render_patch(&self.entries, &returning, self.limits)
        }
    }

    /// Renders the `UPDATE ... RETURNING` statement returning all model columns.
    pub fn render_returning(&self) -> Result<RenderedPatch, PatchError> {
        let meta = table_meta::<P>()?;
        let returning: Vec<&'static str> = meta.columns.iter().map(|c| c.name).collect();
        render_patch(&self.entries, &returning, self.limits)
    }

    /// Executes the patch batch in one transaction and returns `P::Result` in input order.
    pub async fn execute(self, db: &Db) -> Result<Vec<P::Result>, PatchError> {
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
        let rendered = render_patch(&self.entries, &returning, self.limits)?;
        let expected_keys: Vec<String> = self
            .entries
            .iter()
            .map(|e| key_string(&e.extract_key()))
            .collect();
        execute_pg_plan(db, meta, &self.entries, rendered, &expected_keys, |row| {
            let res = P::Result::from_db_row(row)?;
            let key = key_string(&P::key_from_result(&res));
            Ok((key, res))
        })
        .await
    }

    /// Executes a single-row patch and returns its `P::Result`.
    pub async fn execute_one(self, db: &Db) -> Result<P::Result, PatchError> {
        let mut results = self.execute(db).await?;
        results
            .pop()
            .ok_or_else(|| PatchError::SqlError("patch_one returned no result".to_owned()))
    }

    /// Executes the patch batch and returns full `P::Model` rows in input order.
    pub async fn execute_returning(self, db: &Db) -> Result<Vec<P::Model>, PatchError>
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
        let rendered = render_patch(&self.entries, &returning, self.limits)?;
        let expected_keys: Vec<String> = self
            .entries
            .iter()
            .map(|e| key_string(&e.extract_key()))
            .collect();
        execute_pg_plan(db, meta, &self.entries, rendered, &expected_keys, |row| {
            let model = P::Model::from_db_row(row)?;
            let key = key_string(&P::key_from_model(&model));
            Ok((key, model))
        })
        .await
    }

    /// Executes a single-row patch and returns the full updated `P::Model` row.
    pub async fn execute_one_returning(self, db: &Db) -> Result<P::Model, PatchError>
    where
        P::Model: FromDbRow + Send + Unpin,
    {
        let mut rows = self.execute_returning(db).await?;
        rows.pop()
            .ok_or_else(|| PatchError::SqlError("patch_one_returning returned no row".to_owned()))
    }
}

fn table_meta<P: PatchRow>() -> Result<&'static TableMeta, PatchError> {
    match P::Model::meta() {
        Meta::Table(meta) => Ok(meta),
        Meta::SubQuery(_) | Meta::Fragment(_) => Err(PatchError::NotATable),
    }
}

fn map_constraint_error(error: sqlx::Error) -> PatchError {
    match classify_db_error(&error) {
        Some(DbConstraintError::UniqueViolation(msg)) => PatchError::Conflict { detail: msg },
        Some(DbConstraintError::ForeignKeyViolation(msg)) => {
            PatchError::ForeignKeyViolation { detail: msg }
        }
        None => PatchError::Sqlx(error),
    }
}

async fn execute_sqlite_plan<P, R>(
    db: &Db,
    meta: &'static TableMeta,
    entries: &[P],
    returning_cols: &[&str],
    decode_row: impl Fn(&DbRow) -> Result<R, sqlx::Error>,
) -> Result<Vec<R>, PatchError>
where
    P: PatchRow,
{
    let id_cols = P::identity_columns();
    let wg_cols = P::write_guard_columns();
    let dialect = db.dialect();

    db.transaction(|tx| async move {
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let rendered = render_single_entry(meta, entry, returning_cols, dialect)?;
            let row = tx
                .fetch_optional_raw(rendered.sql, rendered.arguments)
                .await
                .map_err(map_constraint_error)?;
            if let Some(row) = row {
                out.push(decode_row(&row)?);
                continue;
            }

            let detail = key_string(&entry.extract_key());
            if meta.version.is_some() && !meta.primary_key.is_empty() && !id_cols.is_empty() {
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
                for (idx, (col, _)) in wg_cols.iter().enumerate() {
                    if entry.bind_single_write_guard(idx, &mut args, &mut dummy)? {
                        where_sql.push_str(" AND ");
                        push_identifier(&mut where_sql, col);
                        where_sql.push_str(" = ?");
                    }
                }
                let diag_sql = format!(
                    "SELECT {select_sql} FROM {} WHERE {where_sql}",
                    quoted(meta.table)
                );
                if tx.fetch_optional_raw(diag_sql, args).await?.is_some() {
                    return Err(PatchError::VersionConflict { detail });
                }
            }
            return Err(PatchError::NotFound { detail });
        }
        Ok(out)
    })
    .await
}

async fn execute_pg_plan<P, R>(
    db: &Db,
    meta: &'static TableMeta,
    entries: &[P],
    rendered: RenderedPatch,
    expected_keys: &[String],
    decode_row: impl Fn(&DbRow) -> Result<(String, R), sqlx::Error>,
) -> Result<Vec<R>, PatchError>
where
    P: PatchRow,
{
    db.transaction(|tx| async move {
        let rows = tx
            .fetch_all_raw(rendered.sql, rendered.arguments)
            .await
            .map_err(map_constraint_error)?;

        let mut returned: HashMap<String, R> = HashMap::with_capacity(rows.len());
        for row in &rows {
            let (key, val) = decode_row(row)?;
            returned.insert(key, val);
        }

        if returned.len() == expected_keys.len() {
            let mut ordered = Vec::with_capacity(expected_keys.len());
            for key in expected_keys {
                let val = returned.remove(key).ok_or_else(|| {
                    PatchError::SqlError(format!("patch RETURNING missing expected key {key}"))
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
            let id_cols = P::identity_columns();
            let wg_cols = P::write_guard_columns();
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

                let mut args = DbArguments::for_dialect(tx.dialect());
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
                        P::bind_identity_column(entries, idx, &mut args, &mut dummy)?;
                        ph += 1;
                        unnest_args.push(format!("${ph}::{pg_ty}[]"));
                        values_cols.push(quoted(&alias));
                        join_clauses.push(format!("_t.{} = _v.{}", quoted(col), quoted(&alias)));
                    }
                    let wg_presences: Vec<Vec<bool>> = entries
                        .iter()
                        .map(PatchRow::write_guard_presences)
                        .collect();
                    for (idx, (col, pg_ty)) in wg_cols.iter().enumerate() {
                        let has_present = wg_presences.iter().any(|r| r[idx]);
                        if !has_present {
                            continue;
                        }
                        let has_absent = wg_presences.iter().any(|r| !r[idx]);
                        let alias = format!("wg_{idx}");
                        P::bind_write_guard_column(entries, idx, &mut args, &mut dummy)?;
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
                    return Err(PatchError::VersionConflict {
                        detail: missing_detail,
                    });
                }
            }
        }

        Err(PatchError::NotFound {
            detail: missing_detail,
        })
    })
    .await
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

fn updated_at_expr(spec: &PatchColumnSpec, dialect: Dialect) -> &'static str {
    if dialect.is_sqlite() {
        match spec.updated_at_default_sql {
            None | Some("now()") => SQLITE_NOW_EXPR,
            Some(other) => other,
        }
    } else {
        spec.updated_at_default_sql.unwrap_or("now()")
    }
}

fn render_single_entry<P: PatchRow>(
    meta: &TableMeta,
    entry: &P,
    returning_cols: &[&str],
    dialect: Dialect,
) -> Result<RenderedPatch, PatchError> {
    let id_cols = P::identity_columns();
    let patch_cols = P::patch_columns();
    let presences = entry.cell_presences();
    if presences.len() != patch_cols.len() {
        return Err(PatchError::SqlError(format!(
            "encoded patch length {} does not match patch column count {}",
            presences.len(),
            patch_cols.len()
        )));
    }

    let mut sql = String::new();
    let mut arguments = DbArguments::for_dialect(dialect);
    let mut values = Vec::new();
    let mut placeholders = 0usize;
    let sqlite = dialect.is_sqlite();

    sql.push_str("UPDATE ");
    push_identifier(&mut sql, meta.table);
    sql.push_str(" SET ");

    let mut first_set = true;
    for (col_idx, spec) in patch_cols.iter().enumerate() {
        if presences[col_idx] {
            if !first_set {
                sql.push_str(", ");
            }
            first_set = false;
            push_identifier(&mut sql, spec.name);
            sql.push_str(" = ");
            if entry.bind_single_cell(col_idx, &mut arguments, &mut values)? {
                placeholders += 1;
                if sqlite {
                    sql.push('?');
                } else {
                    sql.push('$');
                    sql.push_str(&placeholders.to_string());
                }
            } else {
                sql.push_str("NULL");
            }
        } else if spec.is_updated_at {
            if !first_set {
                sql.push_str(", ");
            }
            first_set = false;
            push_identifier(&mut sql, spec.name);
            sql.push_str(" = ");
            sql.push_str(updated_at_expr(spec, dialect));
        }
    }

    if let Some(version_col) = meta.version {
        if !first_set {
            sql.push_str(", ");
        }
        push_identifier(&mut sql, version_col);
        sql.push_str(" = ");
        push_identifier(&mut sql, version_col);
        sql.push_str(" + 1");
    }

    sql.push_str(" WHERE ");
    let before_id = values.len();
    entry.bind_single_identity(&mut arguments, &mut values)?;
    let bound_ids = values.len() - before_id;
    if bound_ids != id_cols.len() {
        return Err(PatchError::KeyColumns {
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

    let wg_cols = P::write_guard_columns();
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
            return Err(PatchError::VersionColumns);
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
        return Err(PatchError::SqlError(
            "patch exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
        ));
    }

    sql.push_str(" RETURNING ");
    for (idx, col) in returning_cols.iter().enumerate() {
        if idx > 0 {
            sql.push_str(", ");
        }
        push_identifier(&mut sql, col);
    }

    Ok(RenderedPatch {
        sql,
        arguments,
        values,
    })
}

/// Renders a single-row `UPDATE ... RETURNING` or multi-row PostgreSQL `UPDATE ... FROM unnest(...) RETURNING`.
pub fn render_patch<P: PatchRow>(
    entries: &[P],
    returning_cols: &[&str],
    limits: PatchLimits,
) -> Result<RenderedPatch, PatchError> {
    let meta = table_meta::<P>()?;
    check_batch_preconditions(entries, limits)?;

    let id_cols = P::identity_columns();
    let patch_cols = P::patch_columns();
    if id_cols.is_empty() {
        return Err(PatchError::SqlError(format!(
            "model '{}' has no identity columns",
            meta.table
        )));
    }
    if patch_cols.is_empty() {
        return Err(PatchError::SqlError(format!(
            "model '{}' has no patchable columns",
            meta.table
        )));
    }
    if returning_cols.is_empty() {
        return Err(PatchError::SqlError(format!(
            "model '{}' has no RETURNING columns",
            meta.table
        )));
    }

    let dialect = Dialect::default_compiled();
    if entries.len() == 1 {
        return render_single_entry(meta, &entries[0], returning_cols, dialect);
    }

    let mut sql = String::new();
    let mut arguments = DbArguments::for_dialect(dialect);
    let mut values = Vec::new();
    let mut placeholders = 0usize;

    let row_presences: Vec<Vec<bool>> = entries.iter().map(PatchRow::cell_presences).collect();
    let col_presences: Vec<ColPresence> = (0..patch_cols.len())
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

    let mut unnest_args = Vec::new();
    let mut values_cols = Vec::new();
    let mut set_clauses = Vec::new();
    let mut where_clauses = Vec::new();

    for (idx, (col, pg_ty)) in id_cols.iter().enumerate() {
        let alias = format!("k_{idx}");
        P::bind_identity_column(entries, idx, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::{pg_ty}[]"));
        values_cols.push(quoted(&alias));
        where_clauses.push(format!("_t.{} = _v.{}", quoted(col), quoted(&alias)));
    }

    let wg_cols = P::write_guard_columns();
    if !wg_cols.is_empty() {
        let wg_presences: Vec<Vec<bool>> = entries
            .iter()
            .map(PatchRow::write_guard_presences)
            .collect();
        for (idx, (col, pg_ty)) in wg_cols.iter().enumerate() {
            let has_present = wg_presences.iter().any(|r| r[idx]);
            if !has_present {
                continue;
            }
            let has_absent = wg_presences.iter().any(|r| !r[idx]);
            let alias = format!("wg_{idx}");
            P::bind_write_guard_column(entries, idx, &mut arguments, &mut values)?;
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
        P::bind_version_column(entries, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::int8[]"));
        values_cols.push(quoted("ver"));
        set_clauses.push(format!(
            "{} = _t.{} + 1",
            quoted(version_col),
            quoted(version_col)
        ));
        where_clauses.push(format!("_t.{} = _v.{}", quoted(version_col), quoted("ver")));
    }

    for (col_idx, (spec, presence)) in patch_cols.iter().zip(col_presences).enumerate() {
        match presence {
            ColPresence::AllAbsent => {
                if spec.is_updated_at {
                    let def_sql = spec.updated_at_default_sql.unwrap_or("now()");
                    set_clauses.push(format!("{} = {def_sql}", quoted(spec.name)));
                }
            }
            ColPresence::AllPresent => {
                let v_alias = format!("v_{col_idx}");
                P::bind_patch_column(entries, col_idx, &mut arguments, &mut values)?;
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
                set_clauses.push(format!("{} = {val_expr}", quoted(spec.name)));
            }
            ColPresence::Mixed => {
                let m_alias = format!("m_{col_idx}");
                let v_alias = format!("v_{col_idx}");
                let mask: Vec<bool> = row_presences.iter().map(|r| r[col_idx]).collect();
                values.push(serde_json::to_value(&mask).expect("bool slice serializes"));
                crate::db::codec::DbCodec::bind_db(&mask, &mut arguments)?;
                placeholders += 1;
                unnest_args.push(format!("${placeholders}::boolean[]"));
                values_cols.push(quoted(&m_alias));

                P::bind_patch_column(entries, col_idx, &mut arguments, &mut values)?;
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
                let else_expr = if spec.is_updated_at {
                    spec.updated_at_default_sql.unwrap_or("now()").to_owned()
                } else {
                    format!("_t.{}", quoted(spec.name))
                };
                set_clauses.push(format!(
                    "{} = CASE WHEN _v.{} THEN {val_expr} ELSE {else_expr} END",
                    quoted(spec.name),
                    quoted(&m_alias),
                ));
            }
        }
    }

    if placeholders > 65535 {
        return Err(PatchError::SqlError(
            "patch exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
        ));
    }

    let ret_sql: String = returning_cols
        .iter()
        .map(|c| format!("_t.{}", quoted(c)))
        .collect::<Vec<_>>()
        .join(", ");

    sql.push_str("UPDATE ");
    push_identifier(&mut sql, meta.table);
    sql.push_str(" AS _t SET ");
    sql.push_str(&set_clauses.join(", "));
    sql.push_str(" FROM unnest(");
    sql.push_str(&unnest_args.join(", "));
    sql.push_str(") AS _v(");
    sql.push_str(&values_cols.join(", "));
    sql.push_str(") WHERE ");
    sql.push_str(&where_clauses.join(" AND "));
    sql.push_str(" RETURNING ");
    sql.push_str(&ret_sql);

    Ok(RenderedPatch {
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
