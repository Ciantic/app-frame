use crate::db::BindList;
use crate::db::ErasedColumn;
use crate::db::FilterOperator;
use crate::db::FilterOperator::*;
use crate::db::Operand;
use crate::db::RawLeaf;
use crate::db::query::Error;
use crate::db::query::render::Renderer;
use crate::db::query::render::extract_text;
use crate::db::query::value::is_array;
use std::sync::Arc;

/// Escapes `*`, `?`, and `[` for use in SQLite case-sensitive `GLOB`.
fn push_glob_literal_char(out: &mut String, ch: char) {
    match ch {
        '*' => out.push_str("[*]"),
        '?' => out.push_str("[?]"),
        '[' => out.push_str("[[]"),
        other => out.push(other),
    }
}

fn escape_glob_pattern(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        push_glob_literal_char(&mut out, ch);
    }
    out
}

/// Converts a SQL `LIKE` pattern (`%`, `_`, `\`) into an equivalent SQLite `GLOB` pattern.
fn like_to_glob(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                if let Some(escaped) = chars.next() {
                    push_glob_literal_char(&mut out, escaped);
                } else {
                    out.push('\\');
                }
            }
            '%' => out.push('*'),
            '_' => out.push('?'),
            other => push_glob_literal_char(&mut out, other),
        }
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
            r.sql.push_str("NOT ");
        }
        r.sql.push_str("EXISTS (SELECT 1 FROM json_each(");
        r.column(column);
        r.sql.push_str(") WHERE value = ");
        r.push(Arc::clone(value))?;
        r.sql.push(')');
        return Ok(());
    }
    if matches!(op, ILike | NotILike) {
        r.sql.push_str("LOWER(");
        r.column(column);
        r.sql.push_str(if negated {
            ") NOT LIKE LOWER("
        } else {
            ") LIKE LOWER("
        });
        r.push(Arc::clone(value))?;
        r.sql.push_str(") ESCAPE '\\'");
        return Ok(());
    }
    let text = extract_text(value, column, col.pg_type())?;
    let pattern = match op {
        Like | NotLike => like_to_glob(&text),
        StartsWith | NotStartsWith => format!("{}*", escape_glob_pattern(&text)),
        EndsWith | NotEndsWith => format!("*{}", escape_glob_pattern(&text)),
        _ => format!("*{}*", escape_glob_pattern(&text)),
    };
    r.column(column);
    r.sql
        .push_str(if negated { " NOT GLOB " } else { " GLOB " });
    r.push(Arc::new(pattern))
}

pub(crate) fn list(
    r: &mut Renderer<'_>,
    col: &'static dyn ErasedColumn,
    op: FilterOperator,
    values: &Arc<dyn BindList>,
) -> Result<(), Error> {
    match op {
        Any | NotAny => {
            r.comparison_column(col);
            r.sql
                .push_str(if op == Any { " IN (" } else { " NOT IN (" });
            r.push_list(Arc::clone(values), values.len())?;
            r.sql.push(')');
        }
        Overlaps | NotOverlaps => {
            if op == NotOverlaps {
                r.sql.push_str("NOT ");
            }
            r.sql.push_str("EXISTS (SELECT 1 FROM json_each(");
            r.column(col.name());
            r.sql.push_str(") WHERE value IN (");
            r.push_list(Arc::clone(values), values.len())?;
            r.sql.push_str("))");
        }
        ContainsAll | NotContainsAll => {
            if op == ContainsAll {
                r.sql.push_str("NOT ");
            }
            r.sql.push_str("EXISTS (SELECT value FROM json_each(");
            r.push(Arc::new(values.as_json().to_string()))?;
            r.sql.push_str(") EXCEPT SELECT value FROM json_each(");
            r.column(col.name());
            r.sql.push_str("))");
        }
        _ => unreachable!(),
    }
    Ok(())
}
