//! Rendering a [`RawQuery`] to SQL and bound parameters for PostgreSQL or SQLite.

use crate::db::ErasedColumn;
use crate::db::Meta;
use crate::db::Queryable;
use crate::db::codec::DbArguments;
use crate::db::codec::Dialect;
use crate::db::query::Bind;
use crate::db::query::BindList;
use crate::db::query::Combinator;
use crate::db::query::Error;
use crate::db::query::Operand;
use crate::db::query::OrderDirection;
use crate::db::query::QueryLimits;
use crate::db::query::RawFilter;
use crate::db::query::RawLeaf;
use crate::db::query::RawOrderTerm;
use crate::db::query::RawQuery;
use crate::db::query::value::is_array;
use crate::db::query::value::is_numeric;
use crate::db::query::value::is_text;
use crate::schema::FilterOperator;
use std::any::Any;
use std::sync::Arc;

/// Wraps a [`BindList`] so `Rendered.values` keeps a uniform `Vec<Arc<dyn Bind>>` slice.
#[derive(Debug)]
struct ListBind(Arc<dyn BindList>);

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
enum Arity {
    One,
    List,
    Two,
    None,
}

fn arity(operator: FilterOperator) -> Arity {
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
fn needs_array_column(operator: FilterOperator) -> bool {
    matches!(
        operator,
        FilterOperator::Overlaps
            | FilterOperator::NotOverlaps
            | FilterOperator::ContainsAll
            | FilterOperator::NotContainsAll
    )
}

/// The operators that require a text column.
fn needs_text_column(operator: FilterOperator) -> bool {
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

/// Escapes `\`, `%`, and `_` for use in `LIKE ... ESCAPE '\'`.
pub(crate) fn escape_like_pattern(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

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

/// The alias a `#[db(subquery = "...")]` model's derived table is given; PostgreSQL requires one.
const SUBQUERY_ALIAS: &str = "subquery";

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
    let mut renderer = Renderer::new(limits, dialect);

    renderer.sql.push_str("SELECT ");
    push_select_list(
        &mut renderer.sql,
        columns,
        raw.select.as_deref(),
        extra_select,
    )?;

    renderer.sql.push_str(" FROM ");
    push_source(meta, &mut renderer.sql)?;

    if !raw.filters.is_empty() {
        renderer.sql.push_str(" WHERE ");
        renderer.level(columns, &raw.filters, Combinator::And, 0)?;
    }

    push_order_by(
        meta,
        columns,
        &raw.order,
        limits,
        dialect,
        &mut renderer.sql,
    )?;

    let effective_limit = if apply_default_limit {
        Some(raw.limit.unwrap_or(limits.default_limit))
    } else {
        raw.limit
    };

    if let Some(limit) = effective_limit {
        if limit == 0 || limit > limits.max_limit {
            return Err(Error::Limit);
        }

        renderer.sql.push_str(" LIMIT ");
        renderer.push(Arc::new(i64::from(limit)))?;
    }

    if let Some(offset) = raw.offset.filter(|offset| *offset != 0) {
        renderer.sql.push_str(" OFFSET ");
        renderer.push(Arc::new(i64::from(offset)))?;
    }

    Ok(Rendered {
        sql: renderer.sql,
        arguments: renderer.arguments,
        values: renderer.values,
    })
}

pub(crate) fn push_select_list(
    sql: &mut String,
    columns: &[&'static dyn ErasedColumn],
    select: Option<&[String]>,
    extra_select: &[&str],
) -> Result<(), Error> {
    match select {
        Some(requested) => {
            if requested.is_empty() {
                return Err(Error::EmptySelection);
            }
            let mut resolved: Vec<&str> = Vec::with_capacity(requested.len() + extra_select.len());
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
            for (index, name) in resolved.iter().enumerate() {
                if index > 0 {
                    sql.push_str(", ");
                }
                push_identifier(sql, name);
            }
        }
        None if extra_select.is_empty() => sql.push('*'),
        None => {
            let mut resolved: Vec<&str> = columns.iter().map(|c| c.name()).collect();
            for &extra in extra_select {
                if !resolved.contains(&extra) {
                    resolved.push(extra);
                }
            }
            for (index, name) in resolved.iter().enumerate() {
                if index > 0 {
                    sql.push_str(", ");
                }
                push_identifier(sql, name);
            }
        }
    }
    Ok(())
}

pub(crate) fn push_order_by(
    meta: Meta,
    columns: &[&'static dyn ErasedColumn],
    order: &[RawOrderTerm],
    limits: &QueryLimits,
    dialect: Dialect,
    sql: &mut String,
) -> Result<(), Error> {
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

    if resolved.is_empty() {
        return Ok(());
    }

    sql.push_str(" ORDER BY ");
    for (index, term) in resolved.iter().enumerate() {
        if index > 0 {
            sql.push_str(", ");
        }
        let numeric_cast = dialect.is_sqlite()
            && find_col(columns, &term.column).is_some_and(|c| is_numeric(c.pg_type()));
        if numeric_cast {
            sql.push_str("CAST(");
            push_identifier(sql, &term.column);
            sql.push_str(" AS REAL)");
        } else {
            push_identifier(sql, &term.column);
        }
        sql.push(' ');
        sql.push_str(match term.direction {
            OrderDirection::Asc => "ASC",
            OrderDirection::Desc => "DESC",
        });
    }

    Ok(())
}

pub(crate) fn find_col(
    columns: &[&'static dyn ErasedColumn],
    name: &str,
) -> Option<&'static dyn ErasedColumn> {
    columns.iter().copied().find(|col| col.name() == name)
}

pub(crate) struct Renderer<'a> {
    pub(crate) sql: String,
    pub(crate) arguments: DbArguments,
    pub(crate) values: Vec<Arc<dyn Bind>>,
    pub(crate) placeholders: usize,
    pub(crate) nodes: usize,
    pub(crate) limits: &'a QueryLimits,
    pub(crate) dialect: Dialect,
}

impl<'a> Renderer<'a> {
    pub(crate) fn new(limits: &'a QueryLimits, dialect: Dialect) -> Self {
        Self {
            sql: String::new(),
            arguments: DbArguments::for_dialect(dialect),
            values: Vec::new(),
            placeholders: 0,
            nodes: 0,
            limits,
            dialect,
        }
    }

    pub(crate) fn next_placeholder(&mut self) {
        self.placeholders += 1;
        if self.dialect.is_sqlite() {
            self.sql.push('?');
        } else {
            self.sql.push('$');
            self.sql.push_str(&self.placeholders.to_string());
        }
    }

    pub(crate) fn level(
        &mut self,
        columns: &[&'static dyn ErasedColumn],
        filters: &[RawFilter],
        combinator: Combinator,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > self.limits.max_filter_depth {
            return Err(Error::Depth);
        }

        for (index, filter) in filters.iter().enumerate() {
            if index > 0 {
                self.sql.push_str(match combinator {
                    Combinator::And => " AND ",
                    Combinator::Or => " OR ",
                });
            }

            self.filter(columns, filter, depth)?;
        }

        Ok(())
    }

    fn filter(
        &mut self,
        columns: &[&'static dyn ErasedColumn],
        filter: &RawFilter,
        depth: usize,
    ) -> Result<(), Error> {
        self.nodes += 1;
        if self.nodes > self.limits.max_filter_nodes {
            return Err(Error::Nodes);
        }

        match filter {
            RawFilter::Leaf(leaf) => self.leaf(columns, leaf),
            RawFilter::Group(group) => {
                if group.filters.is_empty() {
                    return Err(Error::EmptyGroup {
                        combinator: group.combinator,
                    });
                }

                self.sql.push('(');
                self.level(columns, &group.filters, group.combinator, depth + 1)?;
                self.sql.push(')');

                Ok(())
            }
        }
    }

    fn push_placeholders_list(&mut self, len: usize) {
        for i in 0..len {
            if i > 0 {
                self.sql.push_str(", ");
            }
            self.next_placeholder();
        }
    }

    fn leaf(&mut self, columns: &[&'static dyn ErasedColumn], leaf: &RawLeaf) -> Result<(), Error> {
        let Some(col) = find_col(columns, &leaf.column) else {
            return Err(Error::UnknownColumn {
                name: leaf.column.clone(),
                known: columns.iter().map(|c| c.name()).collect(),
            });
        };

        let operator = leaf.operator;
        let column = col.name();
        let sqlite = self.dialect.is_sqlite();
        let numeric = is_numeric(col.pg_type());

        self.check(col, leaf)?;

        match (&leaf.operand, operator) {
            (Operand::None, FilterOperator::IsNull) => {
                self.column(column);
                self.sql.push_str(" IS NULL");
            }
            (Operand::None, FilterOperator::IsNotNull) => {
                self.column(column);
                self.sql.push_str(" IS NOT NULL");
            }
            // `neq` with `null` is the short spelling of `is_not_null`.
            (Operand::None, FilterOperator::Neq) => {
                self.column(column);
                self.sql.push_str(" IS NOT NULL");
            }
            (Operand::One(value), FilterOperator::Contains) => {
                if is_array(col.pg_type()) {
                    if sqlite {
                        self.sql.push_str("EXISTS (SELECT 1 FROM json_each(");
                        self.column(column);
                        self.sql.push_str(") WHERE value = ");
                        self.push(Arc::clone(value))?;
                        self.sql.push(')');
                    } else {
                        self.push(Arc::clone(value))?;
                        self.sql.push_str(" = ANY(");
                        self.column(column);
                        self.sql.push(')');
                    }
                } else if sqlite {
                    let pattern = format!(
                        "*{}*",
                        escape_glob_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" GLOB ");
                    self.push(Arc::new(pattern))?;
                } else {
                    let pattern = format!(
                        "%{}%",
                        escape_like_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" LIKE ");
                    self.push(Arc::new(pattern))?;
                    self.sql.push_str(" ESCAPE '\\'");
                }
            }
            (Operand::One(value), FilterOperator::NotContains) => {
                if is_array(col.pg_type()) {
                    if sqlite {
                        self.sql.push_str("NOT EXISTS (SELECT 1 FROM json_each(");
                        self.column(column);
                        self.sql.push_str(") WHERE value = ");
                        self.push(Arc::clone(value))?;
                        self.sql.push(')');
                    } else {
                        self.sql.push_str("NOT (");
                        self.push(Arc::clone(value))?;
                        self.sql.push_str(" = ANY(");
                        self.column(column);
                        self.sql.push_str("))");
                    }
                } else if sqlite {
                    let pattern = format!(
                        "*{}*",
                        escape_glob_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" NOT GLOB ");
                    self.push(Arc::new(pattern))?;
                } else {
                    let pattern = format!(
                        "%{}%",
                        escape_like_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" NOT LIKE ");
                    self.push(Arc::new(pattern))?;
                    self.sql.push_str(" ESCAPE '\\'");
                }
            }
            (Operand::One(value), FilterOperator::StartsWith) => {
                if sqlite {
                    let pattern = format!(
                        "{}*",
                        escape_glob_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" GLOB ");
                    self.push(Arc::new(pattern))?;
                } else {
                    let pattern = format!(
                        "{}%",
                        escape_like_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" LIKE ");
                    self.push(Arc::new(pattern))?;
                    self.sql.push_str(" ESCAPE '\\'");
                }
            }
            (Operand::One(value), FilterOperator::NotStartsWith) => {
                if sqlite {
                    let pattern = format!(
                        "{}*",
                        escape_glob_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" NOT GLOB ");
                    self.push(Arc::new(pattern))?;
                } else {
                    let pattern = format!(
                        "{}%",
                        escape_like_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" NOT LIKE ");
                    self.push(Arc::new(pattern))?;
                    self.sql.push_str(" ESCAPE '\\'");
                }
            }
            (Operand::One(value), FilterOperator::EndsWith) => {
                if sqlite {
                    let pattern = format!(
                        "*{}",
                        escape_glob_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" GLOB ");
                    self.push(Arc::new(pattern))?;
                } else {
                    let pattern = format!(
                        "%{}",
                        escape_like_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" LIKE ");
                    self.push(Arc::new(pattern))?;
                    self.sql.push_str(" ESCAPE '\\'");
                }
            }
            (Operand::One(value), FilterOperator::NotEndsWith) => {
                if sqlite {
                    let pattern = format!(
                        "*{}",
                        escape_glob_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" NOT GLOB ");
                    self.push(Arc::new(pattern))?;
                } else {
                    let pattern = format!(
                        "%{}",
                        escape_like_pattern(&extract_text(value, column, col.pg_type())?)
                    );
                    self.column(column);
                    self.sql.push_str(" NOT LIKE ");
                    self.push(Arc::new(pattern))?;
                    self.sql.push_str(" ESCAPE '\\'");
                }
            }
            (Operand::One(value), FilterOperator::ILike) if sqlite => {
                self.sql.push_str("LOWER(");
                self.column(column);
                self.sql.push_str(") LIKE LOWER(");
                self.push(Arc::clone(value))?;
                self.sql.push_str(") ESCAPE '\\'");
            }
            (Operand::One(value), FilterOperator::NotILike) if sqlite => {
                self.sql.push_str("LOWER(");
                self.column(column);
                self.sql.push_str(") NOT LIKE LOWER(");
                self.push(Arc::clone(value))?;
                self.sql.push_str(") ESCAPE '\\'");
            }
            (Operand::One(value), FilterOperator::Like) if sqlite => {
                let pattern = like_to_glob(&extract_text(value, column, col.pg_type())?);
                self.column(column);
                self.sql.push_str(" GLOB ");
                self.push(Arc::new(pattern))?;
            }
            (Operand::One(value), FilterOperator::NotLike) if sqlite => {
                let pattern = like_to_glob(&extract_text(value, column, col.pg_type())?);
                self.column(column);
                self.sql.push_str(" NOT GLOB ");
                self.push(Arc::new(pattern))?;
            }
            (Operand::One(value), operator) => {
                let cast = sqlite
                    && numeric
                    && matches!(
                        operator,
                        FilterOperator::Gt
                            | FilterOperator::Gte
                            | FilterOperator::Lt
                            | FilterOperator::Lte
                    );
                if cast {
                    self.sql.push_str("CAST(");
                    self.column(column);
                    self.sql.push_str(" AS REAL) ");
                    self.sql.push_str(symbol(operator));
                    self.sql.push_str(" CAST(");
                    self.push(Arc::clone(value))?;
                    self.sql.push_str(" AS REAL)");
                } else {
                    self.column(column);
                    self.sql.push(' ');
                    self.sql.push_str(symbol(operator));
                    self.sql.push(' ');
                    self.push(Arc::clone(value))?;
                }
            }
            (Operand::Two(low, high), FilterOperator::NotBetween) => {
                if sqlite && numeric {
                    self.sql.push_str("CAST(");
                    self.column(column);
                    self.sql.push_str(" AS REAL) NOT BETWEEN CAST(");
                    self.push(Arc::clone(low))?;
                    self.sql.push_str(" AS REAL) AND CAST(");
                    self.push(Arc::clone(high))?;
                    self.sql.push_str(" AS REAL)");
                } else {
                    self.column(column);
                    self.sql.push_str(" NOT BETWEEN ");
                    self.push(Arc::clone(low))?;
                    self.sql.push_str(" AND ");
                    self.push(Arc::clone(high))?;
                }
            }
            (Operand::Two(low, high), _) => {
                if sqlite && numeric {
                    self.sql.push_str("CAST(");
                    self.column(column);
                    self.sql.push_str(" AS REAL) BETWEEN CAST(");
                    self.push(Arc::clone(low))?;
                    self.sql.push_str(" AS REAL) AND CAST(");
                    self.push(Arc::clone(high))?;
                    self.sql.push_str(" AS REAL)");
                } else {
                    self.column(column);
                    self.sql.push_str(" BETWEEN ");
                    self.push(Arc::clone(low))?;
                    self.sql.push_str(" AND ");
                    self.push(Arc::clone(high))?;
                }
            }
            (Operand::List { values, len }, FilterOperator::Any) => {
                if sqlite {
                    self.column(column);
                    self.sql.push_str(" IN (");
                    self.push_list(Arc::clone(values), *len)?;
                    self.sql.push(')');
                } else {
                    self.column(column);
                    self.sql.push_str(" = ANY(");
                    self.push_list(Arc::clone(values), 1)?;
                    self.sql.push(')');
                }
            }
            (Operand::List { values, len }, FilterOperator::NotAny) => {
                if sqlite {
                    self.column(column);
                    self.sql.push_str(" NOT IN (");
                    self.push_list(Arc::clone(values), *len)?;
                    self.sql.push(')');
                } else {
                    self.column(column);
                    self.sql.push_str(" <> ALL(");
                    self.push_list(Arc::clone(values), 1)?;
                    self.sql.push(')');
                }
            }
            (Operand::List { values, len }, FilterOperator::Overlaps) => {
                if sqlite {
                    self.sql.push_str("EXISTS (SELECT 1 FROM json_each(");
                    self.column(column);
                    self.sql.push_str(") WHERE value IN (");
                    self.push_list(Arc::clone(values), *len)?;
                    self.sql.push_str("))");
                } else {
                    self.column(column);
                    self.sql.push_str(" && ");
                    self.push_list(Arc::clone(values), 1)?;
                }
            }
            (Operand::List { values, len }, FilterOperator::NotOverlaps) => {
                if sqlite {
                    self.sql.push_str("NOT EXISTS (SELECT 1 FROM json_each(");
                    self.column(column);
                    self.sql.push_str(") WHERE value IN (");
                    self.push_list(Arc::clone(values), *len)?;
                    self.sql.push_str("))");
                } else {
                    self.sql.push_str("NOT (");
                    self.column(column);
                    self.sql.push_str(" && ");
                    self.push_list(Arc::clone(values), 1)?;
                    self.sql.push(')');
                }
            }
            (Operand::List { values, len }, FilterOperator::ContainsAll) => {
                if sqlite {
                    self.sql
                        .push_str("(SELECT COUNT(DISTINCT value) FROM json_each(");
                    self.column(column);
                    self.sql.push_str(") WHERE value IN (");
                    self.push_list(Arc::clone(values), *len)?;
                    self.sql.push_str(")) = ");
                    self.push(Arc::new(*len as i64))?;
                } else {
                    self.column(column);
                    self.sql.push_str(" @> ");
                    self.push_list(Arc::clone(values), 1)?;
                }
            }
            (Operand::List { values, len }, FilterOperator::NotContainsAll) => {
                if sqlite {
                    self.sql
                        .push_str("(SELECT COUNT(DISTINCT value) FROM json_each(");
                    self.column(column);
                    self.sql.push_str(") WHERE value IN (");
                    self.push_list(Arc::clone(values), *len)?;
                    self.sql.push_str(")) <> ");
                    self.push(Arc::new(*len as i64))?;
                } else {
                    self.sql.push_str("NOT (");
                    self.column(column);
                    self.sql.push_str(" @> ");
                    self.push_list(Arc::clone(values), 1)?;
                    self.sql.push(')');
                }
            }
            (operand, operator) => {
                return Err(Error::WrongShape {
                    operator,
                    expected: match arity(operator) {
                        Arity::One => "one value",
                        Arity::List => "a non-empty list",
                        Arity::Two => "two values",
                        Arity::None => "no value",
                    },
                    actual: operand.kind().to_owned(),
                });
            }
        }

        Ok(())
    }

    /// Rejects an undeclared operator, one unfit for the column type, or an operand of the wrong arity.
    fn check(&self, col: &'static dyn ErasedColumn, leaf: &RawLeaf) -> Result<(), Error> {
        let operator = leaf.operator;
        let column = col.name();

        if !operator.is_nullary() && !col.query_ops().contains(&operator) {
            return Err(Error::OperatorNotAllowed {
                column,
                operator,
                allowed: col.query_ops(),
            });
        }

        if needs_array_column(operator) && !is_array(col.pg_type()) {
            return Err(Error::ArrayRequired { column, operator });
        }

        if needs_text_column(operator) && !is_text(col.pg_type()) {
            return Err(Error::TextRequired { column, operator });
        }

        if matches!(
            operator,
            FilterOperator::Contains | FilterOperator::NotContains
        ) && !is_array(col.pg_type())
            && !is_text(col.pg_type())
        {
            return Err(Error::ArrayRequired { column, operator });
        }

        if matches!(operator, FilterOperator::Any | FilterOperator::NotAny)
            && is_array(col.pg_type())
        {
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
            (Arity::List, Operand::List { len, .. }) if *len > self.limits.max_list_len => {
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

    fn column(&mut self, column: &str) {
        push_identifier(&mut self.sql, column);
    }

    pub(crate) fn push(&mut self, value: Arc<dyn Bind>) -> Result<(), Error> {
        self.next_placeholder();
        value.bind(&mut self.arguments)?;
        self.values.push(value);

        Ok(())
    }

    pub(crate) fn push_list(
        &mut self,
        values: Arc<dyn BindList>,
        placeholder_count: usize,
    ) -> Result<(), Error> {
        if self.dialect.is_sqlite() {
            self.push_placeholders_list(placeholder_count);
        } else {
            self.next_placeholder();
        }
        values.bind_list(&mut self.arguments)?;
        self.values.push(Arc::new(ListBind(values)));

        Ok(())
    }
}

fn extract_text(
    value: &Arc<dyn Bind>,
    column: &'static str,
    pg_type: &str,
) -> Result<String, Error> {
    if let Some(text) = value.as_any().downcast_ref::<String>() {
        return Ok(text.clone());
    }
    match value.as_json().as_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(Error::WrongType {
            column,
            pg_type: pg_type.to_owned(),
            actual: "non-string".to_owned(),
        }),
    }
}

fn symbol(operator: FilterOperator) -> &'static str {
    match operator {
        FilterOperator::Eq => "=",
        FilterOperator::Neq => "<>",
        FilterOperator::Gt => ">",
        FilterOperator::Gte => ">=",
        FilterOperator::Lt => "<",
        FilterOperator::Lte => "<=",
        FilterOperator::Like => "LIKE",
        FilterOperator::ILike => "ILIKE",
        FilterOperator::NotLike => "NOT LIKE",
        FilterOperator::NotILike => "NOT ILIKE",
        _ => unreachable!("only the symbolic and the pattern operators reach here"),
    }
}

/// The row source of a query: a quoted table, or a subquery wrapped in parentheses with the alias PostgreSQL requires.
pub(crate) fn push_source(meta: Meta, sql: &mut String) -> Result<(), Error> {
    match meta {
        Meta::Table(meta) => push_identifier(sql, meta.table),
        Meta::SubQuery(subquery) => {
            sql.push('(');
            sql.push_str(subquery.sql);
            sql.push_str(") AS ");
            push_identifier(sql, SUBQUERY_ALIAS);
        }
        Meta::Fragment(_) => return Err(Error::NotATable),
    }

    Ok(())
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
