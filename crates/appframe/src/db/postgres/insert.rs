use crate::db::Dialect;
use crate::db::TableMeta;
use crate::db::codec::DbArguments;
use crate::db::insert::query::Assignment;
use crate::db::insert::query::InsertError;
use crate::db::insert::query::InsertRow;
use crate::db::insert::query::RenderedInsert;
use crate::db::insert::query::add_updated_at;
use crate::db::query::render::push_identifier;

pub(crate) fn render<P: InsertRow>(
    meta: &TableMeta,
    entries: &[P],
) -> Result<Vec<RenderedInsert>, InsertError> {
    entries
        .iter()
        .map(|entry| render_entry(meta, entry))
        .collect()
}

fn render_entry<P: InsertRow>(meta: &TableMeta, entry: &P) -> Result<RenderedInsert, InsertError> {
    let mut provided = entry.columns();
    add_updated_at(meta, &mut provided);

    let mut sql = String::new();
    let mut arguments = DbArguments::for_dialect(Dialect::Postgres);
    let mut values = Vec::new();
    let mut placeholders = 0usize;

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
                placeholders += 1;
                sql.push('$');
                sql.push_str(&placeholders.to_string());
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
