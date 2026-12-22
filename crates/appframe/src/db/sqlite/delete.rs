use super::render::push_identifier;
use super::render::quoted;
use crate::db::Db;
use crate::db::DeleteExecutor;
use crate::db::FromDbRow;
use crate::db::SqlDialect;
use crate::db::Sqlite;
use crate::db::SqliteDb;
use crate::db::TableMeta;
use crate::db::batch::key_string;
use crate::db::delete::query::DeleteError;
use crate::db::delete::query::DeleteKey;
use crate::db::delete::query::DeleteLimits;
use crate::db::delete::query::RenderedDelete;
use crate::db::delete::query::check_batch_preconditions;
use crate::db::delete::query::map_constraint_error;
use crate::db::delete::query::table_meta;

impl<K: DeleteKey> DeleteExecutor<K> for SqliteDb
where
    K::Model: crate::db::Table<crate::db::Sqlite>,
{
    async fn execute_delete<R>(
        &self,
        meta: &'static TableMeta,
        entries: &[K],
        returning_cols: &[&str],
        limits: DeleteLimits,
        _result_key: fn(&R) -> String,
    ) -> Result<Vec<R>, DeleteError>
    where
        R: FromDbRow + Send,
    {
        check_batch_preconditions(entries, limits)?;
        let id_cols = K::identity_columns();
        let wg_cols = K::write_guard_columns();

        self.transaction(|tx| async move {
            let mut out = Vec::with_capacity(entries.len());
            for entry in entries {
                let rendered = render_entry(meta, entry, returning_cols)?;
                let row = tx
                    .fetch_optional_raw(rendered.sql, rendered.arguments)
                    .await
                    .map_err(map_constraint_error)?;
                if let Some(row) = row {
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
                        return Err(DeleteError::VersionConflict { detail });
                    }
                }
                return Err(DeleteError::NotFound { detail });
            }
            Ok(out)
        })
        .await
    }
}

pub(crate) fn plan<K: DeleteKey>(
    entries: &[K],
    returning_cols: &[&str],
    limits: DeleteLimits,
) -> Result<Vec<RenderedDelete>, DeleteError> {
    let meta = table_meta::<K>()?;
    check_batch_preconditions(entries, limits)?;
    entries
        .iter()
        .map(|entry| render_entry(meta, entry, returning_cols))
        .collect()
}

fn render_entry<K: DeleteKey>(
    meta: &TableMeta,
    entry: &K,
    returning_cols: &[&str],
) -> Result<RenderedDelete, DeleteError> {
    let id_cols = K::identity_columns();
    let mut sql = String::new();
    let mut arguments = Sqlite.arguments();
    let mut values = Vec::new();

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
        push_identifier(&mut sql, col);
        sql.push_str(" = ?");
    }

    let wg_cols = K::write_guard_columns();
    for (idx, col) in wg_cols.iter().enumerate() {
        if entry.bind_single_write_guard(idx, &mut arguments, &mut values)? {
            sql.push_str(" AND ");
            push_identifier(&mut sql, col);
            sql.push_str(" = ?");
        }
    }

    if let Some(version_col) = meta.version {
        if !entry.bind_single_version(&mut arguments, &mut values)? {
            return Err(DeleteError::VersionColumns);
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

    Ok(RenderedDelete {
        sql,
        arguments,
        values,
    })
}
