use crate::db::Bind;
use crate::db::BindList;
use crate::db::Combinator;
use crate::db::ErasedColumn;
use crate::db::FilterOperator;
use crate::db::FilterOperator::*;
use crate::db::Meta;
use crate::db::Operand;
use crate::db::OrderDirection;
use crate::db::Postgres;
use crate::db::QueryLimits;
use crate::db::RawFilter;
use crate::db::RawLeaf;
use crate::db::RawOrderTerm;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::SqlDialect;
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

pub(super) fn table_parts(table: &str) -> (Option<&str>, &str) {
    match table.split_once('.') {
        Some((schema, name)) => (Some(schema), name),
        None => (None, table),
    }
}

pub(super) fn push_table(sql: &mut String, table: &str) {
    let (schema, name) = table_parts(table);
    if let Some(schema) = schema {
        push_identifier(sql, schema);
        sql.push('.');
    }
    push_identifier(sql, name);
}

pub(super) fn quoted_table(table: &str) -> String {
    let mut sql = String::new();
    push_table(&mut sql, table);
    sql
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
    let mut renderer = PgRenderer::new(limits);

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
        Meta::Table(meta) => push_table(sql, meta.table),
        Meta::SubQuery(subquery) => {
            sql.push('(');
            sql.push_str(subquery.sql.postgres);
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
        push_identifier(sql, &term.column);
        sql.push_str(match term.direction {
            OrderDirection::Asc => " ASC",
            OrderDirection::Desc => " DESC",
        });
    }

    Ok(())
}

pub(crate) fn push_placeholder(sql: &mut String, index: usize) {
    sql.push('$');
    sql.push_str(&index.to_string());
}

pub(crate) struct PgRenderer<'a> {
    pub(crate) sql: String,
    pub(crate) arguments: DbArguments,
    pub(crate) values: Vec<Arc<dyn Bind>>,
    pub(crate) placeholders: usize,
    nodes: usize,
    limits: &'a QueryLimits,
}

impl<'a> PgRenderer<'a> {
    pub(crate) fn new(limits: &'a QueryLimits) -> Self {
        Self::new_with_placeholders(limits, 0)
    }

    pub(crate) fn new_with_placeholders(limits: &'a QueryLimits, placeholders: usize) -> Self {
        Self {
            sql: String::new(),
            arguments: Postgres.arguments(),
            values: Vec::new(),
            placeholders,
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
                push_identifier(&mut self.sql, column);
                self.sql.push(' ');
                self.sql.push_str(symbol(operator));
                self.sql.push(' ');
                self.push(Arc::clone(value))?;
            }
            (Operand::Two(low, high), op) => {
                push_identifier(&mut self.sql, column);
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
                self.sql.push_str("NOT (");
            }
            self.push(Arc::clone(value))?;
            self.sql.push_str(" = ANY(");
            push_identifier(&mut self.sql, column);
            self.sql.push(')');
            if negated {
                self.sql.push(')');
            }
            return Ok(());
        }
        push_identifier(&mut self.sql, column);
        if matches!(op, Like | NotLike | ILike | NotILike) {
            self.sql.push(' ');
            self.sql.push_str(symbol(op));
            self.sql.push(' ');
            return self.push(Arc::clone(value));
        }
        let text = escape_like_pattern(&extract_text(value, column, col.value_kind())?);
        let pattern = match op {
            StartsWith | NotStartsWith => format!("{text}%"),
            EndsWith | NotEndsWith => format!("%{text}"),
            _ => format!("%{text}%"),
        };
        self.sql
            .push_str(if negated { " NOT LIKE " } else { " LIKE " });
        self.push(Arc::new(pattern))?;
        self.sql.push_str(" ESCAPE '\\'");
        Ok(())
    }

    fn list(
        &mut self,
        col: &'static dyn ErasedColumn,
        op: FilterOperator,
        values: &Arc<dyn BindList>,
    ) -> Result<(), Error> {
        let negated = matches!(op, NotOverlaps | NotContainsAll);
        if negated {
            self.sql.push_str("NOT (");
        }
        push_identifier(&mut self.sql, col.name());
        self.sql.push_str(match op {
            Any => " = ANY(",
            NotAny => " <> ALL(",
            Overlaps | NotOverlaps => " && ",
            ContainsAll | NotContainsAll => " @> ",
            _ => unreachable!(),
        });
        self.placeholders += 1;
        push_placeholder(&mut self.sql, self.placeholders);
        values.bind_list(&mut self.arguments)?;
        self.values.push(Arc::new(ListBind(Arc::clone(values))));
        if negated || matches!(op, Any | NotAny) {
            self.sql.push(')');
        }
        Ok(())
    }

    fn push(&mut self, value: Arc<dyn Bind>) -> Result<(), Error> {
        self.placeholders += 1;
        push_placeholder(&mut self.sql, self.placeholders);
        value.bind(&mut self.arguments)?;
        self.values.push(value);
        Ok(())
    }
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

fn symbol(operator: FilterOperator) -> &'static str {
    match operator {
        Eq => "=",
        Neq => "<>",
        Gt => ">",
        Gte => ">=",
        Lt => "<",
        Lte => "<=",
        Like => "LIKE",
        ILike => "ILIKE",
        NotLike => "NOT LIKE",
        NotILike => "NOT ILIKE",
        _ => unreachable!("only the symbolic and the pattern operators reach here"),
    }
}
