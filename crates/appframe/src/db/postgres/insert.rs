use super::render::push_identifier;
use crate::db::Assignment;
use crate::db::InsertError;
use crate::db::Postgres;
use crate::db::RenderedInsert;
use crate::db::SqlDialect;
use crate::db::TableMeta;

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

pub(super) fn render(
    meta: &TableMeta,
    mut provided: Vec<Assignment<'_>>,
) -> Result<RenderedInsert, InsertError> {
    add_updated_at(meta, &mut provided);

    let mut sql = String::new();
    let mut arguments = Postgres.arguments();
    let mut values = Vec::new();

    sql.push_str("INSERT INTO ");
    push_identifier(&mut sql, meta.table);

    if provided.is_empty() {
        sql.push_str(" DEFAULT VALUES");
        push_returning(meta, &mut sql);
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
                super::render::push_placeholder(&mut sql, values.len() + 1);
                value.bind(&mut arguments)?;
                values.push(value.as_json());
            }
            None => sql.push_str("NULL"),
        }
    }

    sql.push(')');
    push_returning(meta, &mut sql);

    Ok(RenderedInsert {
        sql,
        arguments,
        values,
    })
}

fn push_returning(meta: &TableMeta, sql: &mut String) {
    sql.push_str(" RETURNING ");
    for (position, column) in meta.primary_key.iter().enumerate() {
        if position > 0 {
            sql.push_str(", ");
        }
        push_identifier(sql, column);
    }
}
