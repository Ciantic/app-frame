use super::render::push_identifier;
use super::render::quoted;
use crate::db::Db;
use crate::db::DbArguments;
use crate::db::DeleteExecutor;
use crate::db::FromDbRow;
use crate::db::PgDb;
use crate::db::Postgres;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::batch::key_string;
use crate::db::delete::query::DeleteError;
use crate::db::delete::query::DeleteKey;
use crate::db::delete::query::DeleteLimits;
use crate::db::delete::query::RenderedDelete;
use crate::db::delete::query::check_batch_preconditions;
use crate::db::delete::query::map_constraint_error;
use crate::db::delete::query::table_meta;
use std::collections::HashMap;
use std::collections::HashSet;

/// Macro-generated columnar batch-binding hooks for PostgreSQL `DELETE ... USING unnest(...)`.
pub trait PgDeleteKey: DeleteKey {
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

impl<K: PgDeleteKey> DeleteExecutor<K> for PgDb
where
    K::Model: crate::db::Table<crate::db::Postgres>,
{
    async fn execute_delete<R>(
        &self,
        meta: &'static TableMeta,
        entries: &[K],
        returning_cols: &[&str],
        limits: DeleteLimits,
        result_key: fn(&R) -> String,
    ) -> Result<Vec<R>, DeleteError>
    where
        R: FromDbRow + Send,
    {
        let rendered = render(entries, returning_cols, limits)?;
        let expected_keys: Vec<_> = entries
            .iter()
            .map(|entry| key_string(&entry.extract_key()))
            .collect();
        self.transaction(|tx| async move {
            let rows = tx
                .fetch_all_raw(rendered.sql, rendered.arguments)
                .await
                .map_err(map_constraint_error)?;

            let mut returned: HashMap<String, R> = HashMap::with_capacity(rows.len());
            for row in &rows {
                let value = R::from_db_row(row)?;
                returned.insert(result_key(&value), value);
            }

            if returned.len() == expected_keys.len() {
                let mut ordered = Vec::with_capacity(expected_keys.len());
                for key in &expected_keys {
                    let val = returned.remove(key).ok_or_else(|| {
                        DeleteError::SqlError(format!(
                            "delete RETURNING missing expected key {key}"
                        ))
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
                if !missing_indices.is_empty()
                    && !meta.primary_key.is_empty()
                    && !id_cols.is_empty()
                {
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

                    let mut args = Postgres.arguments();
                    let mut dummy = Vec::new();
                    let diag_sql = if missing_indices.len() == 1 {
                        let entry = &entries[missing_indices[0]];
                        entry.bind_single_identity(&mut args, &mut dummy)?;
                        let mut where_sql = String::new();
                        let mut ph = 0usize;
                        for (idx, col) in id_cols.iter().enumerate() {
                            if idx > 0 {
                                where_sql.push_str(" AND ");
                            }
                            ph += 1;
                            where_sql.push_str("_t.");
                            push_identifier(&mut where_sql, col);
                            where_sql.push_str(&format!(" = ${ph}"));
                        }
                        for (idx, col) in wg_cols.iter().enumerate() {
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
                        for (idx, col) in id_cols.iter().enumerate() {
                            let pg_ty = meta
                                .column(col)
                                .expect("column in table metadata")
                                .sql_type
                                .postgres;
                            let alias = format!("k_{idx}");
                            K::bind_identity_column(entries, idx, &mut args, &mut dummy)?;
                            ph += 1;
                            unnest_args.push(format!("${ph}::{pg_ty}[]"));
                            values_cols.push(quoted(&alias));
                            join_clauses.push(format!(
                                "_t.{} = _v.{}",
                                quoted(col),
                                quoted(&alias)
                            ));
                        }
                        let wg_presences: Vec<Vec<bool>> = entries
                            .iter()
                            .map(DeleteKey::write_guard_presences)
                            .collect();
                        for (idx, col) in wg_cols.iter().enumerate() {
                            let has_present = wg_presences.iter().any(|r| r[idx]);
                            if !has_present {
                                continue;
                            }
                            let pg_ty = meta
                                .column(col)
                                .expect("column in table metadata")
                                .sql_type
                                .postgres;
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
                            "SELECT {select_sql} FROM {table_sql} AS _t JOIN unnest({}) AS _v({}) \
                             ON {}",
                            unnest_args.join(", "),
                            values_cols.join(", "),
                            join_clauses.join(" AND ")
                        )
                    };

                    let existing = tx.fetch_all_raw(diag_sql, args).await?;
                    let existing_keys: HashSet<String> = existing
                        .iter()
                        .map(|row| {
                            let pk = K::Key::from_db_row(row)?;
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
}

/// Renders a single-row `DELETE ... RETURNING` or multi-row PostgreSQL `DELETE ... USING unnest(...) RETURNING`.
pub(crate) fn render<K: PgDeleteKey>(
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

    if entries.len() == 1 {
        return render_entry(meta, &entries[0], returning_cols);
    }

    let mut sql = String::new();
    let mut arguments = Postgres.arguments();
    let mut values = Vec::new();
    let mut placeholders = 0usize;

    let mut unnest_args = Vec::new();
    let mut values_cols = Vec::new();
    let mut where_clauses = Vec::new();

    for (idx, col) in id_cols.iter().enumerate() {
        let pg_ty = meta
            .column(col)
            .expect("column in table metadata")
            .sql_type
            .postgres;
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
        for (idx, col) in wg_cols.iter().enumerate() {
            let has_present = wg_presences.iter().any(|r| r[idx]);
            if !has_present {
                continue;
            }
            let pg_ty = meta
                .column(col)
                .expect("column in table metadata")
                .sql_type
                .postgres;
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

fn render_entry<K: DeleteKey>(
    meta: &TableMeta,
    entry: &K,
    returning_cols: &[&str],
) -> Result<RenderedDelete, DeleteError> {
    let id_cols = K::identity_columns();
    let mut sql = String::new();
    let mut arguments = Postgres.arguments();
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

    for (idx, col) in id_cols.iter().enumerate() {
        if idx > 0 {
            sql.push_str(" AND ");
        }
        placeholders += 1;
        push_identifier(&mut sql, col);
        sql.push_str(" = $");
        sql.push_str(&placeholders.to_string());
    }

    let wg_cols = K::write_guard_columns();
    for (idx, col) in wg_cols.iter().enumerate() {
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

    Ok(RenderedDelete {
        sql,
        arguments,
        values,
    })
}
