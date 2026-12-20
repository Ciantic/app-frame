//! Shared query rendering types, validation helpers, and dialect dispatch.

use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::Meta;
use crate::db::Queryable;
use crate::db::codec::DbArguments;
use crate::db::codec::ValueKind;
use crate::db::query::Bind;
use crate::db::query::BindList;
use crate::db::query::Error;
use crate::db::query::Operand;
use crate::db::query::OrderDirection;
use crate::db::query::QueryLimits;
use crate::db::query::RawLeaf;
use crate::db::query::RawOrderTerm;
use crate::db::query::RawQuery;
use crate::schema::FilterOperator;
use std::any::Any;
use std::sync::Arc;

/// Wraps a [`BindList`] so `Rendered.values` keeps a uniform `Vec<Arc<dyn Bind>>` slice.
#[derive(Debug)]
pub(crate) struct ListBind(pub(crate) Arc<dyn BindList>);

impl Bind for ListBind {
    fn bind(&self, arguments: &mut DbArguments) -> Result<(), sqlx::Error> {
        self.0.bind_list(arguments)
    }

    fn as_json(&self) -> serde_json::Value {
        self.0.as_json()
    }

    fn eq_dyn(&self, other: &dyn Bind) -> bool {
        other
            .as_any()
            .downcast_ref::<ListBind>()
            .is_some_and(|rhs| self.0.eq_dyn(&*rhs.0))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The statement `sqlx` executes and the values behind it, as `Query::render` returns them.
pub struct Rendered {
    pub sql: String,
    /// Assembled ahead of the query, ready for execution.
    pub arguments: DbArguments,
    /// The bound values in placeholder order, for assertions and logs.
    pub values: Vec<Arc<dyn Bind>>,
}

impl std::fmt::Debug for Rendered {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Rendered")
            .field("sql", &self.sql)
            .field("values", &self.values_json())
            .finish_non_exhaustive()
    }
}

impl Rendered {
    /// The same values as JSON, for a readable assertion.
    pub fn values_json(&self) -> Vec<serde_json::Value> {
        self.values.iter().map(|value| value.as_json()).collect()
    }
}

/// How many values an operator binds, and in what shape.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arity {
    One,
    List,
    Two,
    None,
}

pub(crate) fn arity(operator: FilterOperator) -> Arity {
    match operator {
        FilterOperator::Any
        | FilterOperator::NotAny
        | FilterOperator::Overlaps
        | FilterOperator::NotOverlaps
        | FilterOperator::ContainsAll
        | FilterOperator::NotContainsAll => Arity::List,
        FilterOperator::Between | FilterOperator::NotBetween => Arity::Two,
        FilterOperator::IsNull | FilterOperator::IsNotNull => Arity::None,
        _ => Arity::One,
    }
}

/// The operators that compare against an array column.
pub(crate) fn needs_array_column(operator: FilterOperator) -> bool {
    matches!(
        operator,
        FilterOperator::Overlaps
            | FilterOperator::NotOverlaps
            | FilterOperator::ContainsAll
            | FilterOperator::NotContainsAll
    )
}

/// The operators that require a text column.
pub(crate) fn needs_text_column(operator: FilterOperator) -> bool {
    matches!(
        operator,
        FilterOperator::Like
            | FilterOperator::ILike
            | FilterOperator::NotLike
            | FilterOperator::NotILike
            | FilterOperator::StartsWith
            | FilterOperator::EndsWith
            | FilterOperator::NotStartsWith
            | FilterOperator::NotEndsWith
    )
}

pub(crate) fn render_model<M: Queryable>(
    raw: &RawQuery,
    limits: &QueryLimits,
    extra_select: &[&str],
    apply_default_limit: bool,
    dialect: Dialect,
) -> Result<Rendered, Error> {
    render_select(
        M::meta(),
        M::query_columns(),
        raw,
        limits,
        extra_select,
        apply_default_limit,
        dialect,
    )
}

pub(crate) fn render_select(
    meta: Meta,
    columns: &[&'static dyn ErasedColumn],
    raw: &RawQuery,
    limits: &QueryLimits,
    extra_select: &[&str],
    apply_default_limit: bool,
    dialect: Dialect,
) -> Result<Rendered, Error> {
    dispatch_dialect!(
        dialect,
        render::render_select(
            meta,
            columns,
            raw,
            limits,
            extra_select,
            apply_default_limit
        )
    )
}

/// Resolves and deduplicates requested and extra select columns, returning `None` for `SELECT *`.
pub(crate) fn resolve_select_columns<'a>(
    columns: &[&'static dyn ErasedColumn],
    select: Option<&[String]>,
    extra_select: &[&'a str],
) -> Result<Option<Vec<&'a str>>, Error> {
    match select {
        Some(requested) => {
            if requested.is_empty() {
                return Err(Error::EmptySelection);
            }
            let mut resolved: Vec<&'a str> =
                Vec::with_capacity(requested.len() + extra_select.len());
            for name in requested {
                let Some(col) = find_col(columns, name) else {
                    return Err(Error::UnknownColumn {
                        name: name.clone(),
                        known: columns.iter().map(|c| c.name()).collect(),
                    });
                };
                if !resolved.contains(&col.name()) {
                    resolved.push(col.name());
                }
            }
            for &extra in extra_select {
                if !resolved.contains(&extra) {
                    resolved.push(extra);
                }
            }
            Ok(Some(resolved))
        }
        None if extra_select.is_empty() => Ok(None),
        None => {
            let mut resolved: Vec<&'a str> = columns.iter().map(|c| c.name()).collect();
            for &extra in extra_select {
                if !resolved.contains(&extra) {
                    resolved.push(extra);
                }
            }
            Ok(Some(resolved))
        }
    }
}

/// Validates requested `ORDER BY` terms and appends missing tiebreaker columns.
pub(crate) fn resolve_order_terms(
    meta: Meta,
    columns: &[&'static dyn ErasedColumn],
    order: &[RawOrderTerm],
    limits: &QueryLimits,
) -> Result<Vec<RawOrderTerm>, Error> {
    if order.len() > limits.max_order_terms {
        return Err(Error::OrderTerms { len: order.len() });
    }

    let mut resolved: Vec<RawOrderTerm> = Vec::with_capacity(order.len() + meta.tiebreaker().len());
    for term in order {
        let Some(col) = find_col(columns, &term.column) else {
            return Err(Error::UnknownColumn {
                name: term.column.clone(),
                known: columns.iter().map(|c| c.name()).collect(),
            });
        };
        if !col.orderable() {
            return Err(Error::NotOrderable { column: col.name() });
        }
        resolved.push(term.clone());
    }

    for &tb in meta.tiebreaker() {
        if !resolved.iter().any(|t| t.column == tb) && find_col(columns, tb).is_some() {
            resolved.push(RawOrderTerm {
                column: tb.to_owned(),
                direction: OrderDirection::Asc,
            });
        }
    }

    Ok(resolved)
}

/// Rejects an undeclared operator, one unfit for the column type, or an operand of the wrong arity.
pub(crate) fn validate_leaf(
    col: &'static dyn ErasedColumn,
    leaf: &RawLeaf,
    limits: &QueryLimits,
) -> Result<(), Error> {
    let operator = leaf.operator;
    let column = col.name();

    if !operator.is_nullary() && !col.query_ops().contains(&operator) {
        return Err(Error::OperatorNotAllowed {
            column,
            operator,
            allowed: col.query_ops(),
        });
    }

    let kind = col.value_kind();

    if needs_array_column(operator) && !kind.is_array() {
        return Err(Error::ArrayRequired { column, operator });
    }

    if needs_text_column(operator) && !kind.is_text() {
        return Err(Error::TextRequired { column, operator });
    }

    if matches!(
        operator,
        FilterOperator::Contains | FilterOperator::NotContains
    ) && !kind.is_array()
        && !kind.is_text()
    {
        return Err(Error::ArrayRequired { column, operator });
    }

    if matches!(operator, FilterOperator::Any | FilterOperator::NotAny) && kind.is_array() {
        return Err(Error::ArrayAny { column });
    }

    match (arity(operator), &leaf.operand) {
        (Arity::One, Operand::One(_)) | (Arity::None, Operand::None) => Ok(()),
        // The two spellings of "there is no value" that are not nullary.
        (Arity::One, Operand::None) if operator == FilterOperator::Neq => Ok(()),
        (Arity::One, Operand::None) if operator == FilterOperator::Eq => {
            Err(Error::NullNotAllowed { column })
        }
        (Arity::Two, Operand::Two(_, _)) => Ok(()),
        (Arity::List, Operand::List { len: 0, .. }) => Err(Error::EmptyList { operator }),
        (Arity::List, Operand::List { len, .. }) if *len > limits.max_list_len => {
            Err(Error::ListTooLong {
                operator,
                len: *len,
            })
        }
        (Arity::List, Operand::List { .. }) => Ok(()),
        (expected, operand) => Err(Error::WrongShape {
            operator,
            expected: match expected {
                Arity::One => "one value",
                Arity::List => "a non-empty list",
                Arity::Two => "two values",
                Arity::None => "no value",
            },
            actual: operand.kind().to_owned(),
        }),
    }
}

pub(crate) fn find_col(
    columns: &[&'static dyn ErasedColumn],
    name: &str,
) -> Option<&'static dyn ErasedColumn> {
    columns.iter().copied().find(|col| col.name() == name)
}

pub(crate) fn extract_text(
    value: &Arc<dyn Bind>,
    column: &'static str,
    kind: ValueKind,
) -> Result<String, Error> {
    if let Some(text) = value.as_any().downcast_ref::<String>() {
        return Ok(text.clone());
    }
    match value.as_json().as_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(Error::WrongType {
            column,
            value_type: kind.as_str(),
            actual: "non-string".to_owned(),
        }),
    }
}

/// Quotes an identifier, doubling an embedded `"`.
pub(crate) fn push_identifier(sql: &mut String, name: &str) {
    sql.push('"');

    for character in name.chars() {
        if character == '"' {
            sql.push('"');
        }
        sql.push(character);
    }

    sql.push('"');
}

pub(crate) fn quoted(ident: &str) -> String {
    let mut out = String::new();
    push_identifier(&mut out, ident);
    out
}
