use super::render::quoted;
use crate::db::Db;
use crate::db::FromDbRow;
use crate::db::MergeExecutor;
use crate::db::SQLITE_NOW_EXPR;
use crate::db::SqlDialect;
use crate::db::Sqlite;
use crate::db::SqliteDb;
use crate::db::TableMeta;
use crate::db::batch::key_string;
use crate::db::merge::MergeStep;
use crate::db::merge::query::MergeAction;
use crate::db::merge::query::MergeError;
use crate::db::merge::query::MergeLimits;
use crate::db::merge::query::MergeOutcome;
use crate::db::merge::query::MergeRow;
use crate::db::merge::query::RenderedMerge;
use crate::db::merge::query::check_batch_preconditions;
use crate::db::merge::query::table_meta;

impl<P: MergeRow> MergeExecutor<P> for SqliteDb
where
    P::Model: crate::db::Table<crate::db::Sqlite>,
{
    async fn execute_merge<R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: MergeLimits,
        _result_key: fn(&R) -> String,
    ) -> Result<Vec<MergeOutcome<R>>, MergeError>
    where
        R: FromDbRow + Send,
    {
        check_batch_preconditions(entries, limits)?;
        let pk_cols = P::pk_columns();
        let id_cols = P::identity_columns();

        self.transaction(|tx| async move {
            let mut out = Vec::with_capacity(entries.len());
            for entry in entries {
                let (statement, mut action, fallback) =
                    match plan_entry(meta, entry, returning_cols)? {
                        MergeStep::Insert(stmt) => (stmt, MergeAction::Inserted, None),
                        MergeStep::Update(stmt) => (stmt, MergeAction::Updated, None),
                        MergeStep::UpdateOrInsert { update, insert } => {
                            (update, MergeAction::Updated, Some(insert))
                        }
                        MergeStep::Merge(_) => unreachable!(),
                    };
                let mut row = tx
                    .fetch_optional_raw(statement.sql, statement.arguments)
                    .await?;
                if row.is_none()
                    && let Some(insert) = fallback
                {
                    row = tx.fetch_optional_raw(insert.sql, insert.arguments).await?;
                    action = MergeAction::Inserted;
                }
                if let Some(row) = row {
                    let row =
                        super::after_triggers(&tx, meta, &pk_cols, returning_cols, row, |args| {
                            entry.bind_single_pk(args, &mut Vec::new())
                        })
                        .await?;
                    out.push(MergeOutcome {
                        action,
                        value: R::from_db_row(&row)?,
                    });
                    continue;
                }
                let detail = key_string(&entry.extract_key());
                if meta.version.is_some() {
                    let mut args = Sqlite.arguments();
                    entry.bind_single_identity(&mut args, &mut Vec::new())?;
                    let predicate = id_cols
                        .iter()
                        .map(|name| {
                            if meta
                                .column(name)
                                .expect("column in table metadata")
                                .nullable
                            {
                                format!("{} IS ?", quoted(name))
                            } else {
                                format!("{} = ?", quoted(name))
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" AND ");
                    let sql = format!("SELECT 1 FROM {} WHERE {predicate}", quoted(meta.table));
                    if tx.fetch_optional_raw(sql, args).await?.is_some() {
                        return Err(MergeError::VersionConflict { detail });
                    }
                }
                return Err(MergeError::NotFound { detail });
            }
            Ok(out)
        })
        .await
    }
}

pub(crate) fn plan<P: MergeRow>(
    entries: &[P],
    returning_cols: &[&str],
    limits: MergeLimits,
) -> Result<Vec<MergeStep>, MergeError> {
    let meta = table_meta::<P>()?;
    check_batch_preconditions(entries, limits)?;
    entries
        .iter()
        .map(|entry| plan_entry(meta, entry, returning_cols))
        .collect()
}

fn plan_entry<P: MergeRow>(
    meta: &TableMeta,
    entry: &P,
    returning: &[&str],
) -> Result<MergeStep, MergeError> {
    if meta.version.is_none() {
        Ok(MergeStep::UpdateOrInsert {
            update: render_update(meta, entry, returning)?,
            insert: render_insert(meta, entry, returning)?,
        })
    } else if entry.has_version() {
        Ok(MergeStep::Update(render_update(meta, entry, returning)?))
    } else {
        Ok(MergeStep::Insert(render_insert(meta, entry, returning)?))
    }
}

fn render_update<P: MergeRow>(
    meta: &TableMeta,
    entry: &P,
    returning_cols: &[&str],
) -> Result<RenderedMerge, MergeError> {
    let pk_cols = P::pk_columns();
    let wg_cols = P::separate_write_guard_columns();
    let merge_cols = P::merge_columns();
    let presences = entry.cell_presences();

    let mut args = Sqlite.arguments();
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
            let def_sql = spec
                .default_sql
                .map(|d| d.sqlite)
                .unwrap_or(SQLITE_NOW_EXPR);
            set_clauses.push(format!("{} = {def_sql}", quoted(spec.name)));
        }
    }
    if set_clauses.is_empty() {
        let pk_col = pk_cols[0];
        set_clauses.push(format!("{} = {}", quoted(pk_col), quoted(pk_col)));
    }

    let mut where_clauses = Vec::new();
    entry.bind_single_pk(&mut args, &mut dummy)?;
    for col in &pk_cols {
        where_clauses.push(format!("{} = ?", quoted(col)));
    }
    for (idx, wg_col) in wg_cols.iter().enumerate() {
        entry.bind_single_write_guard(idx, &mut args, &mut dummy)?;
        if meta
            .column(wg_col)
            .expect("column in table metadata")
            .nullable
        {
            where_clauses.push(format!("{} IS ?", quoted(wg_col)));
        } else {
            where_clauses.push(format!("{} = ?", quoted(wg_col)));
        }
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
    Ok(RenderedMerge {
        sql,
        arguments: args,
        values: dummy,
    })
}

fn render_insert<P: MergeRow>(
    meta: &TableMeta,
    entry: &P,
    returning_cols: &[&str],
) -> Result<RenderedMerge, MergeError> {
    let pk_cols = P::pk_columns();
    let wg_cols = P::separate_write_guard_columns();
    let merge_cols = P::merge_columns();
    let presences = entry.cell_presences();

    let mut args = Sqlite.arguments();
    let mut dummy = Vec::new();
    let mut col_names = Vec::new();
    let mut val_exprs = Vec::new();

    entry.bind_single_pk(&mut args, &mut dummy)?;
    for col in &pk_cols {
        col_names.push(quoted(col));
        val_exprs.push("?".to_owned());
    }
    for (idx, wg_col) in wg_cols.iter().enumerate() {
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
        .map(|c| quoted(c))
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
    Ok(RenderedMerge {
        sql,
        arguments: args,
        values: dummy,
    })
}
