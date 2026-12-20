use crate::db::BindList;
use crate::db::ErasedColumn;
use crate::db::FilterOperator;
use crate::db::FilterOperator::*;
use crate::db::Operand;
use crate::db::OrderDirection;
use crate::db::RawLeaf;
use crate::db::query::Error;
use crate::db::query::render::Renderer;
use crate::db::query::render::extract_text;
use crate::db::query::render::push_identifier;
use crate::db::query::value::is_array;
use std::sync::Arc;

pub(crate) fn push_placeholder(sql: &mut String, index: usize) {
    sql.push('$');
    sql.push_str(&index.to_string());
}

pub(crate) fn push_comparison_column(sql: &mut String, col: &dyn ErasedColumn) {
    push_identifier(sql, col.name());
}

pub(crate) fn push_order_term(
    sql: &mut String,
    _col: Option<&dyn ErasedColumn>,
    column_name: &str,
    direction: OrderDirection,
) {
    push_identifier(sql, column_name);
    sql.push_str(match direction {
        OrderDirection::Asc => " ASC",
        OrderDirection::Desc => " DESC",
    });
}

/// Escapes `\`, `%`, and `_` for use in `LIKE ... ESCAPE '\'`.
fn escape_like_pattern(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(crate) fn pattern(
    r: &mut Renderer<'_>,
    col: &'static dyn ErasedColumn,
    leaf: &RawLeaf,
) -> Result<(), Error> {
    let Operand::One(value) = &leaf.operand else {
        unreachable!()
    };
    let column = col.name();
    let op = leaf.operator;
    let negated = matches!(
        op,
        NotContains | NotStartsWith | NotEndsWith | NotLike | NotILike
    );
    if is_array(col.pg_type()) {
        if negated {
            r.sql.push_str("NOT (");
        }
        r.push(Arc::clone(value))?;
        r.sql.push_str(" = ANY(");
        r.column(column);
        r.sql.push(')');
        if negated {
            r.sql.push(')');
        }
        return Ok(());
    }
    r.column(column);
    if matches!(op, Like | NotLike | ILike | NotILike) {
        r.sql.push(' ');
        r.sql.push_str(crate::db::query::render::symbol(op));
        r.sql.push(' ');
        return r.push(Arc::clone(value));
    }
    let text = escape_like_pattern(&extract_text(value, column, col.pg_type())?);
    let pattern = match op {
        StartsWith | NotStartsWith => format!("{text}%"),
        EndsWith | NotEndsWith => format!("%{text}"),
        _ => format!("%{text}%"),
    };
    r.sql
        .push_str(if negated { " NOT LIKE " } else { " LIKE " });
    r.push(Arc::new(pattern))?;
    r.sql.push_str(" ESCAPE '\\'");
    Ok(())
}

pub(crate) fn list(
    r: &mut Renderer<'_>,
    col: &'static dyn ErasedColumn,
    op: FilterOperator,
    values: &Arc<dyn BindList>,
) -> Result<(), Error> {
    let negated = matches!(op, NotOverlaps | NotContainsAll);
    if negated {
        r.sql.push_str("NOT (");
    }
    r.column(col.name());
    r.sql.push_str(match op {
        Any => " = ANY(",
        NotAny => " <> ALL(",
        Overlaps | NotOverlaps => " && ",
        ContainsAll | NotContainsAll => " @> ",
        _ => unreachable!(),
    });
    r.next_placeholder();
    r.bind_list(Arc::clone(values))?;
    if negated || matches!(op, Any | NotAny) {
        r.sql.push(')');
    }
    Ok(())
}
