use super::render::push_identifier;
use super::render::push_table;
use super::render::quoted;
use super::render::quoted_table;
use crate::db::Assignment;
use crate::db::ColumnMeta;
use crate::db::Db;
use crate::db::DbArguments;
use crate::db::FromDbRow;
use crate::db::InsertError;
use crate::db::InsertExecutor;
use crate::db::InsertLimits;
use crate::db::InsertRow;
use crate::db::PgDb;
use crate::db::Postgres;
use crate::db::RenderedInsert;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::batch::ColPresence;
use crate::db::insert::query::check_batch_preconditions;
use crate::db::insert::query::map_constraint_error;
use crate::db::insert::query::table_meta;

/// Macro-generated columnar batch-binding hooks for PostgreSQL `INSERT ... SELECT ... FROM unnest(...)`.
pub trait PgInsertRow: InsertRow {
    fn bind_insert_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;
}

impl<P: PgInsertRow> InsertExecutor<P> for PgDb
where
    P::Model: crate::db::Table<crate::db::Postgres>,
{
    async fn execute_insert<R>(
        &self,
        _meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: InsertLimits,
    ) -> Result<Vec<R>, InsertError>
    where
        R: FromDbRow + Send,
    {
        let rendered = render(entries, returning_cols, limits)?;
        let expected_len = entries.len();
        self.transaction(|tx| async move {
            let rows = tx
                .fetch_all_raw(rendered.sql, rendered.arguments)
                .await
                .map_err(map_constraint_error)?;
            if rows.len() != expected_len {
                return Err(InsertError::NotInserted { index: rows.len() });
            }
            let mut out = Vec::with_capacity(rows.len());
            for row in &rows {
                out.push(R::from_db_row(row)?);
            }
            Ok(out)
        })
        .await
    }
}

/// Uses VALUES for single rows and mixed identity defaults, and unnest for other batches.
pub(crate) fn render<P: PgInsertRow>(
    entries: &[P],
    returning_cols: &[&str],
    limits: InsertLimits,
) -> Result<RenderedInsert, InsertError> {
    let meta = table_meta::<P>()?;
    check_batch_preconditions(entries, limits)?;
    if returning_cols.is_empty() {
        return Err(InsertError::SqlError(format!(
            "model '{}' has no RETURNING columns",
            meta.table
        )));
    }

    if entries.len() == 1 {
        return render_values(meta, entries, returning_cols);
    }

    let insert_cols = P::insert_columns();
    let row_presences: Vec<Vec<bool>> = entries.iter().map(InsertRow::cell_presences).collect();
    let col_presences: Vec<ColPresence> = (0..insert_cols.len())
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

    // DEFAULT lets PostgreSQL resolve the underlying identity even when the target is a view.
    if insert_cols
        .iter()
        .zip(&col_presences)
        .any(|(name, presence)| {
            matches!(presence, ColPresence::Mixed)
                && meta
                    .column(name)
                    .is_some_and(|column| column.auto_increment.is_some())
        })
    {
        return render_values(meta, entries, returning_cols);
    }

    if col_presences
        .iter()
        .all(|p| matches!(p, ColPresence::AllAbsent))
    {
        let mut sql = String::new();
        sql.push_str("INSERT INTO ");
        push_table(&mut sql, meta.table);
        sql.push_str(" VALUES ");
        for idx in 0..entries.len() {
            if idx > 0 {
                sql.push_str(", ");
            }
            sql.push_str("(DEFAULT)");
        }
        push_returning(returning_cols, &mut sql);
        return Ok(RenderedInsert {
            sql,
            arguments: Postgres.arguments(),
            values: Vec::new(),
        });
    }

    let mut arguments = Postgres.arguments();
    let mut values = Vec::new();
    let mut placeholders = 0usize;
    let mut unnest_args = Vec::new();
    let mut values_cols = Vec::new();

    struct BoundCol {
        presence: ColPresence,
        val_expr: String,
        mask_alias: Option<String>,
    }

    let mut bound: Vec<BoundCol> = Vec::with_capacity(insert_cols.len());
    for (col_idx, (&col_name, &presence)) in insert_cols.iter().zip(&col_presences).enumerate() {
        let col_meta = meta
            .column(col_name)
            .expect("insert column in table metadata");
        let pg_ty = col_meta.sql_type.postgres;
        let is_array = col_meta.value_kind.is_array();
        match presence {
            ColPresence::AllAbsent => bound.push(BoundCol {
                presence,
                val_expr: String::new(),
                mask_alias: None,
            }),
            ColPresence::AllPresent => {
                let v_alias = format!("v_{col_idx}");
                P::bind_insert_column(entries, col_idx, &mut arguments, &mut values)?;
                placeholders += 1;
                let bind_ty = if is_array { "text" } else { pg_ty };
                unnest_args.push(format!("${placeholders}::{bind_ty}[]"));
                values_cols.push(quoted(&v_alias));
                let val_expr = if is_array {
                    format!("_v.{}::{pg_ty}", quoted(&v_alias))
                } else {
                    format!("_v.{}", quoted(&v_alias))
                };
                bound.push(BoundCol {
                    presence,
                    val_expr,
                    mask_alias: None,
                });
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

                P::bind_insert_column(entries, col_idx, &mut arguments, &mut values)?;
                placeholders += 1;
                let bind_ty = if is_array { "text" } else { pg_ty };
                unnest_args.push(format!("${placeholders}::{bind_ty}[]"));
                values_cols.push(quoted(&v_alias));
                let val_expr = if is_array {
                    format!("_v.{}::{pg_ty}", quoted(&v_alias))
                } else {
                    format!("_v.{}", quoted(&v_alias))
                };
                bound.push(BoundCol {
                    presence,
                    val_expr,
                    mask_alias: Some(m_alias),
                });
            }
        }
    }

    if placeholders > 65535 {
        return Err(InsertError::SqlError(
            "insert exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
        ));
    }

    let created_idx = meta
        .created_at
        .and_then(|c| insert_cols.iter().position(|&name| name == c));

    let mut insert_col_names = Vec::new();
    let mut select_exprs = Vec::new();

    for (col_idx, &col_name) in insert_cols.iter().enumerate() {
        let col_meta = meta
            .column(col_name)
            .expect("insert column in table metadata");
        let is_updated_at = meta.updated_at == Some(col_name);
        let col_bound = &bound[col_idx];

        match col_bound.presence {
            ColPresence::AllPresent => {
                insert_col_names.push(quoted(col_name));
                select_exprs.push(col_bound.val_expr.clone());
            }
            ColPresence::AllAbsent => {
                if is_updated_at && let Some(c_idx) = created_idx {
                    let created = &bound[c_idx];
                    match created.presence {
                        ColPresence::AllPresent => {
                            insert_col_names.push(quoted(col_name));
                            select_exprs.push(created.val_expr.clone());
                        }
                        ColPresence::Mixed => {
                            let c_mask = created.mask_alias.as_deref().expect("mixed has mask");
                            let else_sql = mixed_else_expr(col_meta);
                            insert_col_names.push(quoted(col_name));
                            select_exprs.push(format!(
                                "CASE WHEN _v.{} THEN {} ELSE {else_sql} END",
                                quoted(c_mask),
                                created.val_expr,
                            ));
                        }
                        ColPresence::AllAbsent => {}
                    }
                }
            }
            ColPresence::Mixed => {
                let mask = col_bound.mask_alias.as_deref().expect("mixed has mask");
                let expr = if is_updated_at && let Some(c_idx) = created_idx {
                    let created = &bound[c_idx];
                    match created.presence {
                        ColPresence::AllPresent => format!(
                            "CASE WHEN _v.{} THEN {} ELSE {} END",
                            quoted(mask),
                            col_bound.val_expr,
                            created.val_expr,
                        ),
                        ColPresence::Mixed => {
                            let c_mask = created.mask_alias.as_deref().expect("mixed has mask");
                            let else_sql = mixed_else_expr(col_meta);
                            format!(
                                "CASE WHEN _v.{} THEN {} WHEN _v.{} THEN {} ELSE {else_sql} END",
                                quoted(mask),
                                col_bound.val_expr,
                                quoted(c_mask),
                                created.val_expr,
                            )
                        }
                        ColPresence::AllAbsent => {
                            let else_sql = mixed_else_expr(col_meta);
                            format!(
                                "CASE WHEN _v.{} THEN {} ELSE {else_sql} END",
                                quoted(mask),
                                col_bound.val_expr,
                            )
                        }
                    }
                } else {
                    let else_sql = mixed_else_expr(col_meta);
                    format!(
                        "CASE WHEN _v.{} THEN {} ELSE {else_sql} END",
                        quoted(mask),
                        col_bound.val_expr,
                    )
                };
                insert_col_names.push(quoted(col_name));
                select_exprs.push(expr);
            }
        }
    }

    let mut sql = format!(
        "INSERT INTO {} ({}) SELECT {} FROM unnest({}) AS _v({})",
        quoted_table(meta.table),
        insert_col_names.join(", "),
        select_exprs.join(", "),
        unnest_args.join(", "),
        values_cols.join(", "),
    );
    push_returning(returning_cols, &mut sql);

    Ok(RenderedInsert {
        sql,
        arguments,
        values,
    })
}

fn mixed_else_expr(col_meta: &ColumnMeta) -> String {
    if let Some(def) = col_meta.default_sql {
        return def.postgres.to_owned();
    }
    format!("NULL::{}", col_meta.sql_type.postgres)
}

/// An imported row supplies `created_at` but not `updated_at`; reuse it so `now()` does not mark the row modified.
fn add_updated_at(meta: &TableMeta, assignments: &mut Vec<Assignment<'_>>) {
    let (Some(created_at), Some(updated_at)) = (meta.created_at, meta.updated_at) else {
        return;
    };

    if assignments
        .iter()
        .any(|assignment| assignment.column == updated_at)
    {
        return;
    }

    let Some(created) = assignments
        .iter()
        .find(|assignment| assignment.column == created_at)
        .copied()
    else {
        return;
    };

    assignments.push(Assignment {
        column: updated_at,
        value: created.value,
    });
}

fn render_values<P: InsertRow>(
    meta: &TableMeta,
    entries: &[P],
    returning_cols: &[&str],
) -> Result<RenderedInsert, InsertError> {
    let rows: Vec<_> = entries
        .iter()
        .map(|entry| {
            let mut row = entry.columns();
            add_updated_at(meta, &mut row);
            row
        })
        .collect();
    let columns: Vec<_> = meta
        .columns
        .iter()
        .filter(|column| {
            rows.iter()
                .any(|row| row.iter().any(|cell| cell.column == column.name))
        })
        .map(|column| column.name)
        .collect();
    let mut sql = String::from("INSERT INTO ");
    push_table(&mut sql, meta.table);
    let mut arguments = Postgres.arguments();
    let mut values = Vec::new();

    if columns.is_empty() {
        sql.push_str(" DEFAULT VALUES");
    } else {
        sql.push_str(" (");
        for (position, column) in columns.iter().enumerate() {
            if position > 0 {
                sql.push_str(", ");
            }
            push_identifier(&mut sql, column);
        }
        sql.push_str(") VALUES ");
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                sql.push_str(", ");
            }
            sql.push('(');
            for (position, column) in columns.iter().enumerate() {
                if position > 0 {
                    sql.push_str(", ");
                }
                match row
                    .iter()
                    .find(|cell| cell.column == *column)
                    .map(|cell| cell.value)
                {
                    None => sql.push_str("DEFAULT"),
                    Some(None) => sql.push_str("NULL"),
                    Some(Some(value)) => {
                        if values.len() == 65535 {
                            return Err(InsertError::SqlError(
                                "insert exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
                            ));
                        }
                        super::render::push_placeholder(&mut sql, values.len() + 1);
                        value.bind(&mut arguments)?;
                        values.push(value.as_json());
                    }
                }
            }
            sql.push(')');
        }
    }
    push_returning(returning_cols, &mut sql);
    Ok(RenderedInsert {
        sql,
        arguments,
        values,
    })
}

fn push_returning(returning_cols: &[&str], sql: &mut String) {
    sql.push_str(" RETURNING ");
    for (position, column) in returning_cols.iter().enumerate() {
        if position > 0 {
            sql.push_str(", ");
        }
        push_identifier(sql, column);
    }
}
