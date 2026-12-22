//! A `WHERE` clause, `ORDER BY`, `select`, and `include` navigation as data, rendered to `(sql, params)`.

use crate::db::Column;
use crate::db::Columns;
use crate::db::Db;
use crate::db::ErasedColumn;
use crate::db::HasDialect;
use crate::db::Meta;
use crate::db::Queryable;
use crate::db::codec::DbRow;
use crate::db::codec::FromDbRow;
use crate::schema::FilterOperator;
use indexmap::IndexMap;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;

pub mod capability;
mod filter;
pub mod graph;
mod order;
pub mod plan;
pub mod projection;
pub mod relation;
pub(crate) mod render;
mod serde;
pub mod spec;
pub(crate) mod value;

pub use crate::schema::QueryEntitySpec;
pub use crate::schema::QueryFieldSpec;
pub use crate::schema::QueryRelationSpec;
pub use crate::schema::QueryRouteSpec;
pub use filter::ColumnRef;
pub use filter::Combinator;
pub use filter::Filter;
pub use filter::IntoColumns;
pub use filter::Operand;
pub use filter::RawFilter;
pub use filter::RawGroup;
pub use filter::RawLeaf;
pub use graph::GraphRelation;
pub use graph::GraphTable;
pub use graph::QueryGraph;
pub use order::OrderDirection;
pub use order::OrderTerm;
pub use order::RawOrderTerm;
pub use plan::PlannedChildQuery;
pub use plan::PlannedChildSql;
pub use plan::QueryPlan;
pub use projection::QueryProjection;
pub use relation::Relation;
pub use render::Rendered;
pub use value::Bind;
pub use value::BindList;
pub use value::JoinKeyVal;
pub use value::decode_json_list;
pub use value::decode_json_scalar;

/// The largest `LIMIT` a request may ask for by default.
pub const MAX_LIMIT: u32 = 1000;

/// Renders root and split-query `SELECT` statements for a SQL dialect.
pub trait QueryDialect {
    #[doc(hidden)]
    fn render_select(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        raw: &RawQuery,
        limits: &QueryLimits,
        extra_select: &[&str],
        apply_default_limit: bool,
    ) -> Result<Rendered, Error>;

    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    fn render_child_batch_plan(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        local_and_target_cols: (&[&str], &[&str]),
        child_query: &RawQuery,
        is_many: bool,
        extra_select: &[&str],
        limits: &QueryLimits,
    ) -> Result<PlannedChildSql, Error>;
}

/// A database handle that can execute queries and batched child split-queries.
pub trait QueryExecutor: Db<Dialect: QueryDialect> {
    #[doc(hidden)]
    fn execute_child_batches(
        &self,
        planned: &PlannedChildSql,
        key_batches: &[Vec<JoinKeyVal>],
    ) -> impl Future<Output = Result<Vec<DbRow>, Error>> + Send;
}

/// How many `ORDER BY` terms one query may hold by default.
pub const MAX_ORDER: usize = 16;

/// How deeply `and`/`or` may nest by default.
pub const MAX_DEPTH: usize = 8;

/// How many filter nodes one query may hold by default.
pub const MAX_NODES: usize = 64;

/// How many values one list operand may hold by default.
pub const MAX_LIST: usize = 100;

/// How deeply `include`s may nest by default.
pub const MAX_INCLUDE_DEPTH: usize = 3;

/// Safety bounds applied to parsed, planned, and rendered queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryLimits {
    pub default_limit: u32,
    pub max_limit: u32,
    pub max_filter_depth: usize,
    pub max_filter_nodes: usize,
    pub max_order_terms: usize,
    pub max_list_len: usize,
    pub max_include_depth: usize,
}

impl Default for QueryLimits {
    fn default() -> Self {
        Self {
            default_limit: 50,
            max_limit: MAX_LIMIT,
            max_filter_depth: MAX_DEPTH,
            max_filter_nodes: MAX_NODES,
            max_order_terms: MAX_ORDER,
            max_list_len: MAX_LIST,
            max_include_depth: MAX_INCLUDE_DEPTH,
        }
    }
}

/// Type-erased include specification for either a reference (`One`/`OptionalOne`) or a collection (`Many`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawInclude {
    Ref {
        select: Option<Vec<String>>,
        includes: IndexMap<String, RawInclude>,
    },
    Many(RawQuery),
}

/// Type-erased query AST shared by the typed `Query<M>` builder, nested `include_many`, and JSON serde.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawQuery {
    pub select: Option<Vec<String>>,
    pub includes: IndexMap<String, RawInclude>,
    pub filters: Vec<RawFilter>,
    pub order: Vec<RawOrderTerm>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// One query of one model `M`, backed by [`RawQuery`].
pub struct Query<M: Queryable> {
    raw: RawQuery,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Queryable> Clone for Query<M> {
    fn clone(&self) -> Self {
        Self {
            raw: self.raw.clone(),
            _marker: PhantomData,
        }
    }
}

impl<M: Queryable> Query<M> {
    pub fn new() -> Self {
        Self {
            raw: RawQuery {
                select: None,
                includes: IndexMap::new(),
                filters: Vec::new(),
                order: Vec::new(),
                limit: None,
                offset: None,
            },
            _marker: PhantomData,
        }
    }

    pub(crate) fn from_raw(raw: RawQuery) -> Self {
        Self {
            raw,
            _marker: PhantomData,
        }
    }

    pub fn as_raw(&self) -> &RawQuery {
        &self.raw
    }

    pub fn into_raw(self) -> RawQuery {
        self.raw
    }

    pub fn select_cols(&self) -> Option<&[String]> {
        self.raw.select.as_deref()
    }

    pub fn includes(&self) -> &IndexMap<String, RawInclude> {
        &self.raw.includes
    }

    pub fn filter_nodes(&self) -> &[RawFilter] {
        &self.raw.filters
    }

    pub fn order_terms(&self) -> &[RawOrderTerm] {
        &self.raw.order
    }

    pub fn limit_val(&self) -> Option<u32> {
        self.raw.limit
    }

    pub fn offset_val(&self) -> Option<u32> {
        self.raw.offset
    }

    pub fn set_limit(&mut self, limit: Option<u32>) {
        self.raw.limit = limit;
    }

    /// Selects these columns instead of every column; a later call replaces the selection.
    pub fn select(mut self, columns: impl IntoColumns<M::Column>) -> Self {
        let cols: Columns<M::Column> = columns.into_columns();
        self.raw.select = Some(cols.names().map(str::to_owned).collect());
        self
    }

    /// Appends to the top-level conjunction.
    pub fn filters(mut self, filters: impl IntoIterator<Item = Filter<M>>) -> Self {
        self.raw
            .filters
            .extend(filters.into_iter().map(Filter::into_raw));
        self
    }

    /// Appends one filter to the top-level conjunction.
    pub fn push_filter(&mut self, filter: Filter<M>) {
        self.raw.filters.push(filter.into_raw());
    }

    /// Appends to the `ORDER BY` list.
    pub fn order_by(mut self, order: impl IntoIterator<Item = OrderTerm<M>>) -> Self {
        self.raw
            .order
            .extend(order.into_iter().map(OrderTerm::into_raw));
        self
    }

    pub fn limit(mut self, limit: u32) -> Self {
        self.raw.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: u32) -> Self {
        self.raw.offset = Some(offset);
        self
    }

    /// Includes a `One` or `OptionalOne` relation with optional column selection and nested includes.
    pub fn include_ref<Dst: Queryable>(
        mut self,
        rel: Relation<M, Dst>,
        select: Option<impl IntoColumns<Dst::Column>>,
        nested: impl IntoIterator<Item = (String, RawInclude)>,
    ) -> Self {
        let select = select.map(|cols| cols.into_columns().names().map(str::to_owned).collect());
        let includes: IndexMap<String, RawInclude> = nested.into_iter().collect();
        self.raw
            .includes
            .insert(rel.name.to_owned(), RawInclude::Ref { select, includes });
        self
    }

    /// Includes a `Many` collection relation with a nested child `Query<Dst>`.
    pub fn include_many<Dst: Queryable>(
        mut self,
        rel: Relation<M, Dst>,
        child: Query<Dst>,
    ) -> Self {
        self.raw
            .includes
            .insert(rel.name.to_owned(), RawInclude::Many(child.raw));
        self
    }

    /// Flattens same-combinator nesting and drops one-child groups; a top-level `and` joins the conjunction.
    pub fn normalize(mut self) -> Self {
        let mut filters = Vec::with_capacity(self.raw.filters.len());

        for filter in self.raw.filters {
            match filter.normalize() {
                RawFilter::Group(group) if group.combinator == Combinator::And => {
                    filters.extend(group.filters);
                }
                other => filters.push(other),
            }
        }

        self.raw.filters = filters;
        self
    }

    /// Reads the JSON form using a single-table graph and default limits.
    pub fn parse(json: &str) -> Result<Self, Error> {
        let graph = QueryGraph::for_model::<M>();
        serde::parse_with::<M>(json, &graph, &QueryLimits::default())
    }

    /// Reads the JSON form, validating `include`s against `graph` and bounds against `limits`.
    pub fn parse_with(json: &str, graph: &QueryGraph, limits: &QueryLimits) -> Result<Self, Error> {
        serde::parse_with::<M>(json, graph, limits)
    }

    /// The SQL and its parameters rendered for `source`.
    pub fn render(
        &self,
        source: &(impl HasDialect<Dialect: QueryDialect + crate::db::SupportsQuery<M>> + ?Sized),
    ) -> Result<Rendered, Error> {
        render::render_model::<M>(
            &self.raw,
            &QueryLimits::default(),
            &[],
            false,
            source.dialect(),
        )
    }

    /// Renders SQL for `source` with explicit limits, extra join columns, and optional default limit.
    pub fn render_with(
        &self,
        source: &(impl HasDialect<Dialect: QueryDialect + crate::db::SupportsQuery<M>> + ?Sized),
        limits: &QueryLimits,
        extra_select: &[&str],
        apply_default_limit: bool,
    ) -> Result<Rendered, Error> {
        render::render_model::<M>(
            &self.raw,
            limits,
            extra_select,
            apply_default_limit,
            source.dialect(),
        )
    }

    /// Plans full `M` row decoding for `source`, rejecting partial `select` or `include`.
    pub fn plan_models(
        &self,
        source: &(impl HasDialect<Dialect: QueryDialect + crate::db::SupportsQuery<M>> + ?Sized),
        limits: &QueryLimits,
    ) -> Result<QueryPlan<M>, Error>
    where
        M: FromDbRow + Send + Unpin,
    {
        plan::plan_models::<M>(self, limits, source.dialect())
    }

    /// Plans projected `M::Select` row decoding for `source`, requiring an explicit `select` and no `include`.
    pub fn plan_selected(
        &self,
        source: &(impl HasDialect<Dialect: QueryDialect + crate::db::SupportsQuery<M>> + ?Sized),
        limits: &QueryLimits,
    ) -> Result<QueryPlan<M::Select>, Error>
    where
        M::Select: Send + Unpin,
    {
        plan::plan_selected::<M>(self, limits, source.dialect())
    }

    /// Plans dynamic `M::Select` projection decoding for `source` with split-query `include`s.
    pub fn plan_projections(
        &self,
        source: &(impl HasDialect<Dialect: QueryDialect + crate::db::SupportsQuery<M>> + ?Sized),
        graph: &QueryGraph,
        limits: &QueryLimits,
    ) -> Result<QueryPlan<M::Select>, Error>
    where
        M::Select: ::serde::Serialize + Send + Unpin,
    {
        plan::plan_projections::<M>(self, graph, limits, source.dialect())
    }

    /// Plans static DTO projection (`#[derive(DbProjection)]`) for `source`.
    pub fn plan_into<Dto: QueryProjection<M>>(
        &self,
        source: &(impl HasDialect<Dialect: QueryDialect + crate::db::SupportsQuery<M>> + ?Sized),
        limits: &QueryLimits,
    ) -> Result<QueryPlan<Dto>, Error> {
        projection::plan_into::<M, Dto>(self, limits, source.dialect())
    }

    /// Executes the query on `db` and decodes all matching rows into `M`.
    pub async fn fetch_all(
        &self,
        db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    ) -> Result<Vec<M>, Error>
    where
        M: FromDbRow + Send + Unpin,
    {
        if !self.raw.includes.is_empty() {
            return Err(Error::UnsupportedQueryOp {
                message: "`fetch_all` does not support `include`; use `plan_projections` or \
                          `plan_into`"
                    .to_owned(),
            });
        }
        let rendered = self.render(db)?;
        if let Some(select) = &self.raw.select
            && !M::Column::all()
                .iter()
                .all(|column| select.iter().any(|s| s == column.name()))
        {
            return Err(Error::ProjectedModel);
        }
        let rows = db.fetch_all_raw(rendered.sql, rendered.arguments).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(M::from_db_row(&row)?);
        }
        Ok(out)
    }

    /// Executes the query on `db` and decodes exactly one matching row into `M`.
    pub async fn fetch_one(
        &self,
        db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    ) -> Result<M, Error>
    where
        M: FromDbRow + Send + Unpin,
    {
        self.fetch_optional(db)
            .await?
            .ok_or_else(|| Error::Encode(sqlx::Error::RowNotFound))
    }

    /// Executes the query on `db` and decodes at most one matching row into `M`.
    pub async fn fetch_optional(
        &self,
        db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    ) -> Result<Option<M>, Error>
    where
        M: FromDbRow + Send + Unpin,
    {
        if !self.raw.includes.is_empty() {
            return Err(Error::UnsupportedQueryOp {
                message: "`fetch_optional` does not support `include`; use `plan_projections` or \
                          `plan_into`"
                    .to_owned(),
            });
        }
        let rendered = self.render(db)?;
        if let Some(select) = &self.raw.select
            && !M::Column::all()
                .iter()
                .all(|column| select.iter().any(|s| s == column.name()))
        {
            return Err(Error::ProjectedModel);
        }
        let row = db
            .fetch_optional_raw(rendered.sql, rendered.arguments)
            .await?;
        row.map(|row| M::from_db_row(&row).map_err(Error::from))
            .transpose()
    }

    /// Executes a projected query on `db` and decodes rows into `{Model}Select`.
    pub async fn fetch_selected(
        &self,
        db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    ) -> Result<Vec<M::Select>, Error> {
        if self.raw.select.is_none() {
            return Err(Error::MissingSelection);
        }
        if !self.raw.includes.is_empty() {
            return Err(Error::UnsupportedQueryOp {
                message: "`fetch_selected` does not support `include`; use `plan_projections`"
                    .to_owned(),
            });
        }
        let rendered = self.render(db)?;
        let rows = db.fetch_all_raw(rendered.sql, rendered.arguments).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(M::Select::from_db_row(&row)?);
        }
        Ok(out)
    }

    /// Executes a projected query on `db` and decodes exactly one row into `{Model}Select`.
    pub async fn fetch_one_selected(
        &self,
        db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    ) -> Result<M::Select, Error> {
        self.fetch_optional_selected(db)
            .await?
            .ok_or_else(|| Error::Encode(sqlx::Error::RowNotFound))
    }

    /// Executes a projected query on `db` and decodes at most one row into `{Model}Select`.
    pub async fn fetch_optional_selected(
        &self,
        db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    ) -> Result<Option<M::Select>, Error> {
        if self.raw.select.is_none() {
            return Err(Error::MissingSelection);
        }
        if !self.raw.includes.is_empty() {
            return Err(Error::UnsupportedQueryOp {
                message: "`fetch_optional_selected` does not support `include`; use \
                          `plan_projections`"
                    .to_owned(),
            });
        }
        let rendered = self.render(db)?;
        let row = db
            .fetch_optional_raw(rendered.sql, rendered.arguments)
            .await?;
        row.map(|row| M::Select::from_db_row(&row).map_err(Error::from))
            .transpose()
    }
}

impl<M: Queryable> Default for Query<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: Queryable> fmt::Debug for Query<M> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Query")
            .field("select", &self.raw.select)
            .field("includes", &self.raw.includes)
            .field("filters", &self.raw.filters)
            .field("order", &self.raw.order)
            .field("limit", &self.raw.limit)
            .field("offset", &self.raw.offset)
            .finish()
    }
}

impl<M: Queryable> PartialEq for Query<M> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<M: Queryable> Eq for Query<M> {}

/// Everything a request can be rejected for; Display names the column and the problem.
#[derive(Debug)]
pub enum Error {
    UnknownColumn {
        name: String,
        known: Vec<&'static str>,
    },
    UnknownOperator {
        name: String,
    },
    /// The column does not list the operator in its `query_ops`.
    OperatorNotAllowed {
        column: &'static str,
        operator: FilterOperator,
        allowed: &'static [FilterOperator],
    },
    /// The value has the wrong JSON shape for the operator.
    WrongShape {
        operator: FilterOperator,
        expected: &'static str,
        actual: String,
    },
    /// The value has the wrong type for the column.
    WrongType {
        column: &'static str,
        value_type: &'static str,
        actual: String,
    },
    /// The value has the right shape but does not parse, such as a bad uuid.
    InvalidValue {
        column: &'static str,
        value_type: &'static str,
        reason: String,
    },
    /// The column type has no JSON spelling.
    UnsupportedType {
        column: &'static str,
        value_type: &'static str,
    },
    /// A list operator was given an empty list.
    EmptyList {
        operator: FilterOperator,
    },
    ListTooLong {
        operator: FilterOperator,
        len: usize,
    },
    /// `eq` with `null`, which has one spelling: the bare key.
    NullNotAllowed {
        column: &'static str,
    },
    /// `is_null` and `is_not_null` take `true`.
    NotTrue {
        operator: FilterOperator,
    },
    /// `contains` and friends need an array column (or text column for `contains`).
    ArrayRequired {
        column: &'static str,
        operator: FilterOperator,
    },
    /// `starts_with` / `ends_with` / `like` need a text column.
    TextRequired {
        column: &'static str,
        operator: FilterOperator,
    },
    /// `any` needs a scalar column; an array column has `overlaps`.
    ArrayAny {
        column: &'static str,
    },
    DuplicateKey {
        key: String,
    },
    EmptyGroup {
        combinator: Combinator,
    },
    /// The model has a column named `and` or `or`, which wins over the combinator key, so no group spelling.
    CombinatorShadowed {
        combinator: Combinator,
    },
    /// A top-level key that is not `select`, `include`, `filters`, `order_by`, `limit` or `offset`.
    UnknownKey {
        key: String,
    },
    /// More than `max_filter_depth` nested groups.
    Depth,
    /// More than `max_filter_nodes` filter nodes.
    Nodes,
    /// `limit` is 0 or exceeds `max_limit`.
    Limit,
    /// The model is a fragment, which has no row source to read.
    NotATable,
    /// A column that did not declare `#[db(orderable)]`.
    NotOrderable {
        column: &'static str,
    },
    /// A direction that is neither `asc` nor `desc`.
    UnknownDirection {
        name: String,
    },
    /// An `order_by` entry that is not a column name with an optional direction.
    InvalidOrder {
        value: String,
    },
    /// More than `max_order_terms` terms.
    OrderTerms {
        len: usize,
    },
    /// A selection with no columns, which is neither `SELECT *` nor valid SQL.
    EmptySelection,
    /// A `select` that omits a column required by [`Query::plan_models`] and [`Query::fetch_all`].
    ProjectedModel,
    /// [`Query::plan_selected`] or [`Query::fetch_selected`] on a query with no `select`.
    MissingSelection,
    /// Unknown or non-includable relation on a model.
    UnknownRelation {
        relation: String,
        table: String,
    },
    /// Invalid relation configuration in `QueryGraph` or cardinality mismatch.
    InvalidRelation {
        relation: String,
        reason: String,
    },
    /// Include nesting exceeds `max_include_depth`.
    IncludeDepth {
        max: usize,
    },
    /// Unexpected key inside a reference `include` object.
    UnexpectedIncludeKey {
        relation: String,
        key: String,
    },
    /// Reference include was not an object or cardinality mismatched.
    InvalidIncludeShape {
        relation: String,
        expected: &'static str,
    },
    /// Required `One` relation had no matching child row.
    MissingRequiredRelatedRow {
        relation: String,
    },
    /// Required `One` relation had a `NULL` or missing join key on parent.
    MissingJoinKey {
        relation: String,
    },
    /// Operation not supported by the chosen query execution mode.
    UnsupportedQueryOp {
        message: String,
    },
    /// sqlx refused a value while the arguments were assembled, or failed during execution.
    Encode(sqlx::Error),
    Json(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnknownColumn { name, known } => write!(
                formatter,
                "unknown column `{name}`; expected one of: {}",
                known.join(", ")
            ),
            Error::UnknownOperator { name } => write!(
                formatter,
                "operator `{name}` is not known; expected one of: {}",
                FilterOperator::names().collect::<Vec<_>>().join(", ")
            ),
            Error::OperatorNotAllowed {
                column,
                operator,
                allowed,
            } => {
                let allowed: Vec<&str> = allowed.iter().map(|allowed| allowed.as_str()).collect();

                write!(
                    formatter,
                    "operator `{}` is not allowed on column `{column}`; its query_ops are: {}",
                    operator.as_str(),
                    if allowed.is_empty() {
                        "none".to_owned()
                    } else {
                        allowed.join(", ")
                    },
                )
            }
            Error::WrongShape {
                operator,
                expected,
                actual,
            } => write!(
                formatter,
                "`{}` takes {expected}, got {actual}",
                operator.as_str()
            ),
            Error::WrongType {
                column,
                value_type,
                actual,
            } => write!(
                formatter,
                "column `{column}` is {value_type}, the value is {actual}"
            ),
            Error::InvalidValue {
                column,
                value_type,
                reason,
            } => write!(formatter, "column `{column}` is {value_type}, {reason}"),
            Error::UnsupportedType { column, value_type } => write!(
                formatter,
                "column `{column}` is {value_type}, which has no JSON filter value"
            ),
            Error::EmptyList { operator } => {
                write!(
                    formatter,
                    "`{}` needs at least one value",
                    operator.as_str()
                )
            }
            Error::ListTooLong { operator, len } => write!(
                formatter,
                "`{}` accepts at most {MAX_LIST} values, got {len}",
                operator.as_str()
            ),
            Error::NullNotAllowed { column } => {
                write!(formatter, "use `{column}`: null, or `{column}__neq`: null")
            }
            Error::NotTrue { operator } => write!(
                formatter,
                "`{}` takes `true`, not `false`",
                operator.as_str()
            ),
            Error::ArrayRequired { column, operator } => write!(
                formatter,
                "column `{column}` is not an array, so `{}` does not apply; use `any` instead",
                operator.as_str()
            ),
            Error::TextRequired { column, operator } => write!(
                formatter,
                "column `{column}` is not text, so `{}` does not apply",
                operator.as_str()
            ),
            Error::ArrayAny { column } => write!(
                formatter,
                "column `{column}` is an array, so `any` does not apply; use `overlaps`, \
                 `contains_all` or `contains` instead"
            ),
            Error::DuplicateKey { key } => write!(formatter, "duplicate key `{key}`"),
            Error::EmptyGroup { combinator } => write!(
                formatter,
                "`{}` needs at least one filter",
                combinator.as_str()
            ),
            Error::CombinatorShadowed { combinator } => write!(
                formatter,
                "the model has a column named `{}`, which wins over the key, so a `{}` group has \
                 no JSON form",
                combinator.as_str(),
                combinator.as_str(),
            ),
            Error::UnknownKey { key } => write!(
                formatter,
                "unknown key `{key}`; a query takes `select`, `include`, `filters`, `order_by`, \
                 `limit` and `offset`"
            ),
            Error::Depth => write!(formatter, "filters nest deeper than {MAX_DEPTH} levels"),
            Error::Nodes => write!(
                formatter,
                "the query has more than {MAX_NODES} filter nodes"
            ),
            Error::Limit => write!(formatter, "`limit` must be between 1 and {MAX_LIMIT}"),
            Error::NotATable => {
                formatter.write_str("the model is a `#[db(fragment)]`, which has no table to query")
            }
            Error::NotOrderable { column } => write!(
                formatter,
                "column `{column}` is not orderable; add `#[db(orderable)]` to it"
            ),
            Error::UnknownDirection { name } => write!(
                formatter,
                "order direction `{name}` is not known; expected one of: {}",
                OrderDirection::names().collect::<Vec<_>>().join(", ")
            ),
            Error::InvalidOrder { value } => write!(
                formatter,
                "`order_by` entry `{value}` is not a column name with an optional `asc` or `desc`"
            ),
            Error::OrderTerms { len } => write!(
                formatter,
                "`order_by` takes at most {MAX_ORDER} columns, got {len}"
            ),
            Error::EmptySelection => formatter.write_str(
                "a selection needs at least one column; omit `select` to read every column",
            ),
            Error::ProjectedModel => formatter.write_str(
                "`fetch_all`/`plan_models` decodes every column; the query selects a subset, so \
                 call `fetch_selected`/`plan_selected` or omit `select`",
            ),
            Error::MissingSelection => formatter.write_str(
                "`fetch_selected`/`plan_selected` decodes a projection; the query has no \
                 `select`, so call `fetch_all`/`plan_models` or name the columns",
            ),
            Error::UnknownRelation { relation, table } => write!(
                formatter,
                "unknown or non-includable relation `{relation}` on `{table}`"
            ),
            Error::InvalidRelation { relation, reason } => {
                write!(formatter, "invalid relation `{relation}`: {reason}")
            }
            Error::IncludeDepth { max } => {
                write!(
                    formatter,
                    "include nesting exceeds max_include_depth ({max})"
                )
            }
            Error::UnexpectedIncludeKey { relation, key } => write!(
                formatter,
                "unexpected key `{key}` in reference include `{relation}`; only `select` and \
                 `include` are allowed"
            ),
            Error::InvalidIncludeShape { relation, expected } => {
                write!(formatter, "include `{relation}` expected {expected}")
            }
            Error::MissingRequiredRelatedRow { relation } => {
                write!(
                    formatter,
                    "missing required related row for relation `{relation}`"
                )
            }
            Error::MissingJoinKey { relation } => {
                write!(
                    formatter,
                    "missing non-null join key for required relation `{relation}`"
                )
            }
            Error::UnsupportedQueryOp { message } => formatter.write_str(message),
            Error::Encode(error) => error.fmt(formatter),
            Error::Json(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Encode(error) => Some(error),
            Error::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Error::Encode(error)
    }
}
