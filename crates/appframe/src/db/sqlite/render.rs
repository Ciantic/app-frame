use crate::db::Bind;
use crate::db::BindList;
use crate::db::Combinator;
use crate::db::ErasedColumn;
use crate::db::FilterOperator;
use crate::db::FilterOperator::*;
use crate::db::Meta;
use crate::db::Operand;
use crate::db::OrderDirection;
use crate::db::QueryLimits;
use crate::db::RawFilter;
use crate::db::RawLeaf;
use crate::db::RawOrderTerm;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::SqlDialect;
use crate::db::Sqlite;
use crate::db::codec::DbArguments;
use crate::db::query::Error;
use crate::db::query::render::Arity;
use crate::db::query::render::ListBind;
use crate::db::query::render::arity;
use crate::db::query::render::extract_text;
use crate::db::query::render::find_col;
use crate::db::query::render::needs_text_column;
use crate::db::query::render::validate_leaf;
use std::sync::Arc;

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

/// Resolves and deduplicates requested and extra select columns, returning `None` for `SELECT *`.
fn resolve_select_columns<'a>(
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
fn resolve_order_terms(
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

pub(crate) fn render_select(
    meta: Meta,
    columns: &[&'static dyn ErasedColumn],
    raw: &RawQuery,
    limits: &QueryLimits,
    extra_select: &[&str],
    apply_default_limit: bool,
) -> Result<Rendered, Error> {
    let mut renderer = SqliteRenderer::new(limits);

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

    push_order_by(meta, columns, &raw.order, limits, &mut renderer.sql)?;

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
    match resolve_select_columns(columns, select, extra_select)? {
        None => sql.push('*'),
        Some(resolved) => {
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

/// The row source of a query: a quoted table, or a subquery wrapped in parentheses with an alias.
pub(crate) fn push_source(meta: Meta, sql: &mut String) -> Result<(), Error> {
    match meta {
        Meta::Table(meta) => push_identifier(sql, meta.table),
        Meta::SubQuery(subquery) => {
            sql.push('(');
            sql.push_str(subquery.sql.sqlite);
            sql.push_str(") AS ");
            push_identifier(sql, "subquery");
        }
        Meta::Fragment(_) => return Err(Error::NotATable),
    }

    Ok(())
}

pub(crate) fn push_order_by(
    meta: Meta,
    columns: &[&'static dyn ErasedColumn],
    order: &[RawOrderTerm],
    limits: &QueryLimits,
    sql: &mut String,
) -> Result<(), Error> {
    let resolved = resolve_order_terms(meta, columns, order, limits)?;
    if resolved.is_empty() {
        return Ok(());
    }

    sql.push_str(" ORDER BY ");
    for (index, term) in resolved.iter().enumerate() {
        if index > 0 {
            sql.push_str(", ");
        }
        let col = find_col(columns, &term.column);
        if col.is_some_and(|c| super::is_sqlite_decimal(c.sql_type().sqlite)) {
            sql.push_str("CAST(");
            push_identifier(sql, &term.column);
            sql.push_str(" AS TEXT) COLLATE appframe_decimal");
        } else {
            push_identifier(sql, &term.column);
        }
        let explicit_nulls = col.is_some_and(|c| c.nullable());
        sql.push_str(match (term.direction, explicit_nulls) {
            (OrderDirection::Asc, true) => " ASC NULLS LAST",
            (OrderDirection::Desc, true) => " DESC NULLS FIRST",
            (OrderDirection::Asc, false) => " ASC",
            (OrderDirection::Desc, false) => " DESC",
        });
    }

    Ok(())
}

pub(crate) struct SqliteRenderer<'a> {
    pub(crate) sql: String,
    pub(crate) arguments: DbArguments,
    pub(crate) values: Vec<Arc<dyn Bind>>,
    nodes: usize,
    limits: &'a QueryLimits,
}

impl<'a> SqliteRenderer<'a> {
    pub(crate) fn new(limits: &'a QueryLimits) -> Self {
        Self {
            sql: String::new(),
            arguments: Sqlite.arguments(),
            values: Vec::new(),
            nodes: 0,
            limits,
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

    fn leaf(&mut self, columns: &[&'static dyn ErasedColumn], leaf: &RawLeaf) -> Result<(), Error> {
        let Some(col) = find_col(columns, &leaf.column) else {
            return Err(Error::UnknownColumn {
                name: leaf.column.clone(),
                known: columns.iter().map(|c| c.name()).collect(),
            });
        };

        let operator = leaf.operator;
        let column = col.name();

        validate_leaf(col, leaf, self.limits)?;

        match (&leaf.operand, operator) {
            (Operand::None, IsNull) => {
                push_identifier(&mut self.sql, column);
                self.sql.push_str(" IS NULL");
            }
            (Operand::None, IsNotNull) => {
                push_identifier(&mut self.sql, column);
                self.sql.push_str(" IS NOT NULL");
            }
            // `neq` with `null` is the short spelling of `is_not_null`.
            (Operand::None, Neq) => {
                push_identifier(&mut self.sql, column);
                self.sql.push_str(" IS NOT NULL");
            }
            (Operand::One(_), op)
                if needs_text_column(op) || matches!(op, Contains | NotContains) =>
            {
                self.pattern(col, leaf)?;
            }
            (Operand::One(value), operator) => {
                self.comparison_column(col);
                self.sql.push(' ');
                self.sql.push_str(symbol(operator));
                self.sql.push(' ');
                self.push(Arc::clone(value))?;
            }
            (Operand::Two(low, high), op) => {
                self.comparison_column(col);
                self.sql.push_str(if op == NotBetween {
                    " NOT BETWEEN "
                } else {
                    " BETWEEN "
                });
                self.push(Arc::clone(low))?;
                self.sql.push_str(" AND ");
                self.push(Arc::clone(high))?;
            }
            (Operand::List { values, .. }, op) => self.list(col, op, values)?,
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

    fn comparison_column(&mut self, col: &dyn ErasedColumn) {
        if super::is_sqlite_decimal(col.sql_type().sqlite) {
            self.sql.push_str("CAST(");
            push_identifier(&mut self.sql, col.name());
            self.sql.push_str(" AS TEXT) COLLATE appframe_decimal");
        } else {
            push_identifier(&mut self.sql, col.name());
        }
    }

    fn push_placeholders(&mut self, count: usize) {
        for i in 0..count {
            if i > 0 {
                self.sql.push_str(", ");
            }
            self.sql.push('?');
        }
    }

    fn pattern(&mut self, col: &'static dyn ErasedColumn, leaf: &RawLeaf) -> Result<(), Error> {
        let Operand::One(value) = &leaf.operand else {
            unreachable!()
        };
        let column = col.name();
        let op = leaf.operator;
        let negated = matches!(
            op,
            NotContains | NotStartsWith | NotEndsWith | NotLike | NotILike
        );
        if col.value_kind().is_array() {
            if negated {
                self.sql.push_str("NOT ");
            }
            self.sql.push_str("EXISTS (SELECT 1 FROM json_each(");
            push_identifier(&mut self.sql, column);
            self.sql.push_str(") WHERE value = ");
            self.push(Arc::clone(value))?;
            self.sql.push(')');
            return Ok(());
        }
        if matches!(op, ILike | NotILike) {
            self.sql.push_str("LOWER(");
            push_identifier(&mut self.sql, column);
            self.sql.push_str(if negated {
                ") NOT LIKE LOWER("
            } else {
                ") LIKE LOWER("
            });
            self.push(Arc::clone(value))?;
            self.sql.push_str(") ESCAPE '\\'");
            return Ok(());
        }
        let text = extract_text(value, column, col.value_kind())?;
        let pattern = match op {
            Like | NotLike => like_to_glob(&text),
            StartsWith | NotStartsWith => format!("{}*", escape_glob_pattern(&text)),
            EndsWith | NotEndsWith => format!("*{}", escape_glob_pattern(&text)),
            _ => format!("*{}*", escape_glob_pattern(&text)),
        };
        push_identifier(&mut self.sql, column);
        self.sql
            .push_str(if negated { " NOT GLOB " } else { " GLOB " });
        self.push(Arc::new(pattern))
    }

    fn list(
        &mut self,
        col: &'static dyn ErasedColumn,
        op: FilterOperator,
        values: &Arc<dyn BindList>,
    ) -> Result<(), Error> {
        match op {
            Any | NotAny => {
                self.comparison_column(col);
                self.sql
                    .push_str(if op == Any { " IN (" } else { " NOT IN (" });
                self.push_placeholders(values.len());
                values.bind_list(&mut self.arguments)?;
                self.values.push(Arc::new(ListBind(Arc::clone(values))));
                self.sql.push(')');
            }
            Overlaps | NotOverlaps => {
                if op == NotOverlaps {
                    self.sql.push_str("NOT ");
                }
                self.sql.push_str("EXISTS (SELECT 1 FROM json_each(");
                push_identifier(&mut self.sql, col.name());
                self.sql.push_str(") WHERE value IN (");
                self.push_placeholders(values.len());
                values.bind_list(&mut self.arguments)?;
                self.values.push(Arc::new(ListBind(Arc::clone(values))));
                self.sql.push_str("))");
            }
            ContainsAll | NotContainsAll => {
                if op == ContainsAll {
                    self.sql.push_str("NOT ");
                }
                self.sql.push_str("EXISTS (SELECT value FROM json_each(");
                self.push(Arc::new(values.as_json().to_string()))?;
                self.sql.push_str(") EXCEPT SELECT value FROM json_each(");
                push_identifier(&mut self.sql, col.name());
                self.sql.push_str("))");
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn push(&mut self, value: Arc<dyn Bind>) -> Result<(), Error> {
        self.sql.push('?');
        value.bind(&mut self.arguments)?;
        self.values.push(value);
        Ok(())
    }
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

fn symbol(operator: FilterOperator) -> &'static str {
    match operator {
        Eq => "=",
        Neq => "<>",
        Gt => ">",
        Gte => ">=",
        Lt => "<",
        Lte => "<=",
        _ => unreachable!("only the symbolic operators reach here"),
    }
}
