use super::render::push_identifier;
use crate::db::Assignment;
use crate::db::Db;
use crate::db::FromDbRow;
use crate::db::InsertError;
use crate::db::InsertExecutor;
use crate::db::InsertLimits;
use crate::db::InsertRow;
use crate::db::RenderedInsert;
use crate::db::SqlDialect;
use crate::db::Sqlite;
use crate::db::SqliteDb;
use crate::db::TableMeta;
use crate::db::insert::query::check_batch_preconditions;
use crate::db::insert::query::map_constraint_error;
use crate::db::insert::query::table_meta;

impl<P: InsertRow> InsertExecutor<P> for SqliteDb
where
    P::Model: crate::db::Table<crate::db::Sqlite>,
{
    async fn execute_insert<R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: InsertLimits,
    ) -> Result<Vec<R>, InsertError>
    where
        R: FromDbRow + Send,
    {
        check_batch_preconditions(entries, limits)?;
        let statements: Vec<RenderedInsert> = entries
            .iter()
            .map(|entry| render_entry(meta, entry.columns(), returning_cols))
            .collect::<Result<_, _>>()?;

        self.transaction(|tx| async move {
            let mut rows = Vec::with_capacity(statements.len());
            for (index, statement) in statements.into_iter().enumerate() {
                match tx.fetch_one_raw(statement.sql, statement.arguments).await {
                    Ok(row) => rows.push(R::from_db_row(&row)?),
                    Err(sqlx::Error::RowNotFound) => {
                        return Err(InsertError::NotInserted { index });
                    }
                    Err(error) => return Err(map_constraint_error(error)),
                }
            }
            Ok(rows)
        })
        .await
    }
}

pub(crate) fn plan<P: InsertRow>(
    entries: &[P],
    returning_cols: &[&str],
    limits: InsertLimits,
) -> Result<Vec<RenderedInsert>, InsertError> {
    let meta = table_meta::<P>()?;
    check_batch_preconditions(entries, limits)?;
    entries
        .iter()
        .map(|entry| render_entry(meta, entry.columns(), returning_cols))
        .collect()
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

fn render_entry(
    meta: &TableMeta,
    mut provided: Vec<Assignment<'_>>,
    returning_cols: &[&str],
) -> Result<RenderedInsert, InsertError> {
    add_updated_at(meta, &mut provided);

    let mut sql = String::new();
    let mut arguments = Sqlite.arguments();
    let mut values = Vec::new();

    sql.push_str("INSERT INTO ");
    push_identifier(&mut sql, meta.table);

    if provided.is_empty() {
        sql.push_str(" DEFAULT VALUES");
        push_returning(returning_cols, &mut sql);
        return Ok(RenderedInsert {
            sql,
            arguments,
            values,
        });
    }

    let assignments: Vec<Assignment<'_>> = meta
        .columns
        .iter()
        .filter_map(|column| {
            provided
                .iter()
                .find(|assignment| assignment.column == column.name)
                .copied()
        })
        .collect();
    debug_assert_eq!(
        assignments.len(),
        provided.len(),
        "an insert input named a column outside the model"
    );

    sql.push_str(" (");
    for (position, assignment) in assignments.iter().enumerate() {
        if position > 0 {
            sql.push_str(", ");
        }
        push_identifier(&mut sql, assignment.column);
    }

    sql.push_str(") VALUES (");
    for (position, assignment) in assignments.iter().enumerate() {
        if position > 0 {
            sql.push_str(", ");
        }
        match assignment.value {
            Some(value) => {
                sql.push('?');
                value.bind(&mut arguments)?;
                values.push(value.as_json());
            }
            None => sql.push_str("NULL"),
        }
    }

    sql.push(')');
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
