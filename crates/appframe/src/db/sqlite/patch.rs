use crate::db::Db;
use crate::db::DbArguments;
use crate::db::DbRow;
use crate::db::TableMeta;
use crate::db::batch::key_string;
use crate::db::patch::query::PatchError;
use crate::db::patch::query::PatchRow;
use crate::db::patch::query::map_constraint_error;
use crate::db::patch::query::render_single_entry;
use crate::db::query::render::push_identifier;
use crate::db::query::render::quoted;

pub(crate) async fn execute<P, R>(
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
                let row = super::after_triggers(&tx, meta, &id_cols, returning_cols, row, |args| {
                    entry.bind_single_identity(args, &mut Vec::new())
                })
                .await?;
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
