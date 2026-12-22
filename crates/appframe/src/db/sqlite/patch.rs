use super::render::push_identifier;
use super::render::quoted;
use crate::db::Db;
use crate::db::FromDbRow;
use crate::db::PatchExecutor;
use crate::db::SQLITE_NOW_EXPR;
use crate::db::SqlDialect;
use crate::db::Sqlite;
use crate::db::SqliteDb;
use crate::db::TableMeta;
use crate::db::batch::key_string;
use crate::db::patch::query::PatchError;
use crate::db::patch::query::PatchLimits;
use crate::db::patch::query::PatchRow;
use crate::db::patch::query::RenderedPatch;
use crate::db::patch::query::check_batch_preconditions;
use crate::db::patch::query::map_constraint_error;
use crate::db::patch::query::table_meta;

impl<P: PatchRow> PatchExecutor<P> for SqliteDb
where
    P::Model: crate::db::Table<crate::db::Sqlite>,
{
    async fn execute_patch<R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: PatchLimits,
        _result_key: fn(&R) -> String,
    ) -> Result<Vec<R>, PatchError>
    where
        R: FromDbRow + Send,
    {
        check_batch_preconditions(entries, limits)?;
        let id_cols = P::identity_columns();
        let wg_cols = P::write_guard_columns();

        self.transaction(|tx| async move {
            let mut out = Vec::with_capacity(entries.len());
            for entry in entries {
                let rendered = render_entry(meta, entry, returning_cols)?;
                let row = tx
                    .fetch_optional_raw(rendered.sql, rendered.arguments)
                    .await
                    .map_err(map_constraint_error)?;
                if let Some(row) = row {
                    let row =
                        super::after_triggers(&tx, meta, &id_cols, returning_cols, row, |args| {
                            entry.bind_single_identity(args, &mut Vec::new())
                        })
                        .await?;
                    out.push(R::from_db_row(&row)?);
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
                    let mut args = Sqlite.arguments();
                    let mut dummy = Vec::new();
                    entry.bind_single_identity(&mut args, &mut dummy)?;
                    let mut where_sql = String::new();
                    for (idx, col) in id_cols.iter().enumerate() {
                        if idx > 0 {
                            where_sql.push_str(" AND ");
                        }
                        push_identifier(&mut where_sql, col);
                        where_sql.push_str(" = ?");
                    }
                    for (idx, col) in wg_cols.iter().enumerate() {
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
}

pub(crate) fn plan<P: PatchRow>(
    entries: &[P],
    returning_cols: &[&str],
    limits: PatchLimits,
) -> Result<Vec<RenderedPatch>, PatchError> {
    let meta = table_meta::<P>()?;
    check_batch_preconditions(entries, limits)?;
    entries
        .iter()
        .map(|entry| render_entry(meta, entry, returning_cols))
        .collect()
}

fn render_entry<P: PatchRow>(
    meta: &TableMeta,
    entry: &P,
    returning_cols: &[&str],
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
    let mut arguments = Sqlite.arguments();
    let mut values = Vec::new();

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
                sql.push('?');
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
            let expression = spec
                .updated_at_default
                .map(|d| d.sqlite)
                .unwrap_or(SQLITE_NOW_EXPR);
            sql.push_str(expression);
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
    for (idx, col) in id_cols.iter().enumerate() {
        if idx > 0 {
            sql.push_str(" AND ");
        }
        push_identifier(&mut sql, col);
        sql.push_str(" = ?");
    }

    let wg_cols = P::write_guard_columns();
    for (idx, col) in wg_cols.iter().enumerate() {
        if entry.bind_single_write_guard(idx, &mut arguments, &mut values)? {
            sql.push_str(" AND ");
            push_identifier(&mut sql, col);
            sql.push_str(" = ?");
        }
    }

    if let Some(version_col) = meta.version {
        if !entry.bind_single_version(&mut arguments, &mut values)? {
            return Err(PatchError::VersionColumns);
        }
        sql.push_str(" AND ");
        push_identifier(&mut sql, version_col);
        sql.push_str(" = ?");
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
