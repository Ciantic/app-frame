//! The JSON form: `select`, `include`, `filters`, `order_by`, `limit` and `offset`.

use crate::db::Cardinality;
use crate::db::ErasedColumn;
use crate::db::Queryable;
use crate::db::query::Combinator;
use crate::db::query::Error;
use crate::db::query::Operand;
use crate::db::query::OrderDirection;
use crate::db::query::Query;
use crate::db::query::QueryGraph;
use crate::db::query::QueryLimits;
use crate::db::query::RawFilter;
use crate::db::query::RawGroup;
use crate::db::query::RawInclude;
use crate::db::query::RawLeaf;
use crate::db::query::RawOrderTerm;
use crate::db::query::RawQuery;
use crate::db::query::graph::source_name_of;
use crate::db::query::render::find_col;
use crate::db::query::value;
use crate::schema::FilterOperator;
use indexmap::IndexMap;
use serde::Deserialize;
use serde::Serialize;
use serde::de::Error as _;
use serde::de::MapAccess;
use serde::de::Visitor;
use serde::ser::Error as _;
use serde::ser::SerializeMap;
use serde_json::Value;
use std::marker::PhantomData;

impl<M: Queryable> Serialize for Query<M> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RawQuerySer::<M> {
            raw: &self.raw,
            columns: M::query_columns(),
            _marker: PhantomData,
        }
        .serialize(serializer)
    }
}

struct RawQuerySer<'a, M: Queryable> {
    raw: &'a RawQuery,
    columns: &'a [&'static dyn ErasedColumn],
    _marker: PhantomData<fn() -> M>,
}

impl<M: Queryable> Serialize for RawQuerySer<'_, M> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;

        if let Some(select) = &self.raw.select {
            map.serialize_entry("select", select)?;
        }
        if !self.raw.includes.is_empty() {
            map.serialize_entry("include", &IncludeMapSer(&self.raw.includes))?;
        }
        if !self.raw.filters.is_empty() {
            map.serialize_entry(
                "filters",
                &Level {
                    filters: &self.raw.filters,
                    columns: self.columns,
                },
            )?;
        }
        if !self.raw.order.is_empty() {
            let terms: Vec<String> = self
                .raw
                .order
                .iter()
                .map(|term| format!("{} {}", term.column, term.direction.as_str()))
                .collect();

            map.serialize_entry("order_by", &terms)?;
        }
        if let Some(limit) = self.raw.limit {
            map.serialize_entry("limit", &limit)?;
        }
        if let Some(offset) = self.raw.offset {
            map.serialize_entry("offset", &offset)?;
        }

        map.end()
    }
}

struct IncludeMapSer<'a>(&'a IndexMap<String, RawInclude>);

impl Serialize for IncludeMapSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, inc) in self.0 {
            map.serialize_entry(name, &IncludeSer(inc))?;
        }
        map.end()
    }
}

struct IncludeSer<'a>(&'a RawInclude);

impl Serialize for IncludeSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            RawInclude::Ref { select, includes } => {
                let mut map = serializer.serialize_map(None)?;
                if let Some(select) = select {
                    map.serialize_entry("select", select)?;
                }
                if !includes.is_empty() {
                    map.serialize_entry("include", &IncludeMapSer(includes))?;
                }
                map.end()
            }
            RawInclude::Many(child) => {
                let mut map = serializer.serialize_map(None)?;
                if let Some(select) = &child.select {
                    map.serialize_entry("select", select)?;
                }
                if !child.includes.is_empty() {
                    map.serialize_entry("include", &IncludeMapSer(&child.includes))?;
                }
                if !child.filters.is_empty() {
                    map.serialize_entry(
                        "filters",
                        &Level {
                            filters: &child.filters,
                            columns: &[],
                        },
                    )?;
                }
                if !child.order.is_empty() {
                    let terms: Vec<String> = child
                        .order
                        .iter()
                        .map(|term| format!("{} {}", term.column, term.direction.as_str()))
                        .collect();
                    map.serialize_entry("order_by", &terms)?;
                }
                if let Some(limit) = child.limit {
                    map.serialize_entry("limit", &limit)?;
                }
                if let Some(offset) = child.offset {
                    map.serialize_entry("offset", &offset)?;
                }
                map.end()
            }
        }
    }
}

/// One filter object: flat keys for an implicit conjunction, or an explicit `and` list when keys would collide.
struct Level<'a> {
    filters: &'a [RawFilter],
    columns: &'a [&'static dyn ErasedColumn],
}

impl Serialize for Level<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut keys = Vec::with_capacity(self.filters.len());
        let mut collision = false;

        for filter in self.filters {
            let key = match filter {
                RawFilter::Leaf(leaf) => leaf_key(leaf),
                RawFilter::Group(group) => {
                    reserved(self.columns, group.combinator).map_err(S::Error::custom)?;
                    group.combinator.as_str().to_owned()
                }
            };

            collision |= keys.contains(&key);
            keys.push(key);
        }

        let mut map = serializer.serialize_map(Some(if collision { 1 } else { keys.len() }))?;

        if collision {
            map.serialize_entry(
                "and",
                &Children {
                    filters: self.filters,
                    columns: self.columns,
                },
            )?;

            return map.end();
        }

        for (filter, key) in self.filters.iter().zip(&keys) {
            match filter {
                RawFilter::Leaf(leaf) => map.serialize_entry(key, &leaf_value(leaf))?,
                RawFilter::Group(group) => map.serialize_entry(
                    key,
                    &Children {
                        filters: &group.filters,
                        columns: self.columns,
                    },
                )?,
            }
        }

        map.end()
    }
}

/// A combinator key a column name shadows is unreachable, so the query has no JSON form then.
fn reserved(columns: &[&'static dyn ErasedColumn], combinator: Combinator) -> Result<(), Error> {
    if find_col(columns, combinator.as_str()).is_some() {
        return Err(Error::CombinatorShadowed { combinator });
    }

    Ok(())
}

/// One level's children, written as an array with one object per child.
struct Children<'a> {
    filters: &'a [RawFilter],
    columns: &'a [&'static dyn ErasedColumn],
}

impl Serialize for Children<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;

        let mut sequence = serializer.serialize_seq(Some(self.filters.len()))?;

        for filter in self.filters {
            sequence.serialize_element(&Child {
                filter,
                columns: self.columns,
            })?;
        }

        sequence.end()
    }
}

/// One filter as its own object, which is what an `and`/`or` array holds.
struct Child<'a> {
    filter: &'a RawFilter,
    columns: &'a [&'static dyn ErasedColumn],
}

impl Serialize for Child<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;

        match self.filter {
            RawFilter::Leaf(leaf) => map.serialize_entry(&leaf_key(leaf), &leaf_value(leaf))?,
            RawFilter::Group(group) => {
                reserved(self.columns, group.combinator).map_err(S::Error::custom)?;
                map.serialize_entry(
                    group.combinator.as_str(),
                    &Children {
                        filters: &group.filters,
                        columns: self.columns,
                    },
                )?;
            }
        }

        map.end()
    }
}

/// The key a leaf is written under: the bare column for `eq` and `is_null`, `column__operator` otherwise.
fn leaf_key(leaf: &RawLeaf) -> String {
    let name = leaf.column.as_str();

    match leaf.operator {
        FilterOperator::Eq | FilterOperator::IsNull => name.to_owned(),
        // `IS NOT NULL` has a shorter spelling, and it round-trips.
        FilterOperator::IsNotNull => format!("{name}__neq"),
        operator => format!("{name}__{}", operator.as_str()),
    }
}

fn leaf_value(leaf: &RawLeaf) -> Value {
    match &leaf.operand {
        Operand::None => Value::Null,
        Operand::One(value) => value.as_json(),
        Operand::Two(low, high) => Value::Array(vec![low.as_json(), high.as_json()]),
        Operand::List { values, .. } => values.as_json(),
    }
}

impl<'de, M: Queryable> Deserialize<'de> for Query<M> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let graph = QueryGraph::for_model::<M>();
        let limits = QueryLimits::default();
        let meta = M::meta();
        let source_name = source_name_of::<M>(meta);
        let columns = M::query_columns();
        match parse_raw_from_deserializer(deserializer, source_name, columns, &graph, &limits, 0)? {
            Ok(raw) => Ok(Query::from_raw(raw)),
            Err(error) => Err(D::Error::custom(error)),
        }
    }
}

/// Reads the JSON form, keeping a rejected request's own variant.
pub(crate) fn parse_with<M: Queryable>(
    json: &str,
    graph: &QueryGraph,
    limits: &QueryLimits,
) -> Result<Query<M>, Error> {
    let mut deserializer = serde_json::Deserializer::from_str(json);
    let meta = M::meta();
    let source_name = source_name_of::<M>(meta);
    let columns = M::query_columns();

    match parse_raw_from_deserializer(&mut deserializer, source_name, columns, graph, limits, 0) {
        Ok(Ok(raw)) => Ok(Query::from_raw(raw)),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(Error::Json(error)),
    }
}

fn parse_raw_from_deserializer<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    source_name: &str,
    columns: &[&'static dyn ErasedColumn],
    graph: &QueryGraph,
    limits: &QueryLimits,
    include_depth: usize,
) -> Result<Result<RawQuery, Error>, D::Error> {
    deserializer.deserialize_map(QueryVisitor {
        source_name,
        columns,
        graph,
        limits,
        include_depth,
    })
}

struct QueryVisitor<'a> {
    source_name: &'a str,
    columns: &'a [&'static dyn ErasedColumn],
    graph: &'a QueryGraph,
    limits: &'a QueryLimits,
    include_depth: usize,
}

impl<'de> Visitor<'de> for QueryVisitor<'_> {
    type Value = Result<RawQuery, Error>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            "a query object, holding `select`, `include`, `filters`, `order_by`, `limit` and \
             `offset`",
        )
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut query = RawQuery::default();
        let mut seen: Vec<String> = Vec::new();

        // Drain the map even after a rejection: a half-read map would turn the problem into "trailing characters".
        let mut rejected = None;

        while let Some(key) = map.next_key::<String>()? {
            if rejected.is_some() {
                map.next_value::<serde::de::IgnoredAny>()?;
                continue;
            }

            if seen.contains(&key) {
                rejected = Some(Error::DuplicateKey { key });
                map.next_value::<serde::de::IgnoredAny>()?;
                continue;
            }
            seen.push(key.clone());

            match key.as_str() {
                "select" => match select(self.columns, map.next_value()?) {
                    Ok(selected) => query.select = Some(selected),
                    Err(error) => rejected = Some(error),
                },
                "include" => {
                    let val = map.next_value::<Value>()?;
                    match parse_include_map(
                        self.source_name,
                        self.graph,
                        self.limits,
                        self.include_depth,
                        &val,
                    ) {
                        Ok(includes) => query.includes = includes,
                        Err(error) => rejected = Some(error),
                    }
                }
                "filters" => {
                    let parsed = map.next_value_seed(FilterLevelSeed {
                        columns: self.columns,
                        limits: self.limits,
                        depth: 0,
                    })?;
                    match parsed {
                        Ok(filters) => query.filters = filters,
                        Err(error) => rejected = Some(error),
                    }
                }
                "order_by" => match order_by(self.columns, self.limits, map.next_value()?) {
                    Ok(order) => query.order = order,
                    Err(error) => rejected = Some(error),
                },
                "limit" => query.limit = Some(map.next_value()?),
                "offset" => query.offset = Some(map.next_value()?),
                _ => {
                    rejected = Some(Error::UnknownKey { key });
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
        }

        Ok(match rejected {
            Some(error) => Err(error),
            None => Ok(query),
        })
    }
}

fn parse_include_map(
    source_name: &str,
    graph: &QueryGraph,
    limits: &QueryLimits,
    include_depth: usize,
    value: &Value,
) -> Result<IndexMap<String, RawInclude>, Error> {
    let Some(obj) = value.as_object() else {
        return Err(Error::InvalidIncludeShape {
            relation: "include".to_owned(),
            expected: "a JSON object",
        });
    };
    if obj.is_empty() {
        return Ok(IndexMap::new());
    }
    if include_depth >= limits.max_include_depth {
        return Err(Error::IncludeDepth {
            max: limits.max_include_depth,
        });
    }

    let mut out = IndexMap::with_capacity(obj.len());
    for (rel_name, inc_val) in obj {
        let Some(rel) = graph.find_relation(source_name, rel_name) else {
            return Err(Error::UnknownRelation {
                relation: rel_name.clone(),
                table: source_name.to_owned(),
            });
        };
        let Some(dst) = graph.find_table(rel.dst_table) else {
            return Err(Error::UnknownRelation {
                relation: rel_name.clone(),
                table: rel.dst_table.to_owned(),
            });
        };

        match rel.cardinality {
            Cardinality::One | Cardinality::OptionalOne => {
                let Some(inc_obj) = inc_val.as_object() else {
                    return Err(Error::InvalidIncludeShape {
                        relation: rel_name.clone(),
                        expected: "a JSON object",
                    });
                };
                let mut sel = None;
                let mut nested = IndexMap::new();
                for (k, v) in inc_obj {
                    match k.as_str() {
                        "select" => {
                            let names: Vec<String> =
                                serde_json::from_value(v.clone()).map_err(Error::Json)?;
                            sel = Some(select(dst.columns, names)?);
                        }
                        "include" => {
                            nested = parse_include_map(
                                dst.source_name,
                                graph,
                                limits,
                                include_depth + 1,
                                v,
                            )?;
                        }
                        _ => {
                            return Err(Error::UnexpectedIncludeKey {
                                relation: rel_name.clone(),
                                key: k.clone(),
                            });
                        }
                    }
                }
                out.insert(
                    rel_name.clone(),
                    RawInclude::Ref {
                        select: sel,
                        includes: nested,
                    },
                );
            }
            Cardinality::Many => {
                let child = parse_raw_from_deserializer(
                    inc_val,
                    dst.source_name,
                    dst.columns,
                    graph,
                    limits,
                    include_depth + 1,
                )
                .map_err(Error::Json)??;
                out.insert(rel_name.clone(), RawInclude::Many(child));
            }
        }
    }

    Ok(out)
}

/// Reads `order_by`, resolving names through `columns` and rejecting columns without `#[db(orderable)]`.
fn order_by(
    columns: &[&'static dyn ErasedColumn],
    limits: &QueryLimits,
    requested: Vec<String>,
) -> Result<Vec<RawOrderTerm>, Error> {
    if requested.len() > limits.max_order_terms {
        return Err(Error::OrderTerms {
            len: requested.len(),
        });
    }

    let mut order = Vec::with_capacity(requested.len());
    for value in requested {
        let mut words = value.split_whitespace();
        let Some(name) = words.next() else {
            return Err(Error::InvalidOrder { value });
        };

        let Some(column) = find_col(columns, name) else {
            return Err(Error::UnknownColumn {
                name: name.to_owned(),
                known: names(columns),
            });
        };

        let direction = match words.next() {
            None => OrderDirection::Asc,
            Some(direction) => {
                OrderDirection::from_name(direction).ok_or_else(|| Error::UnknownDirection {
                    name: direction.to_owned(),
                })?
            }
        };

        if words.next().is_some() {
            return Err(Error::InvalidOrder { value });
        }
        if !column.orderable() {
            return Err(Error::NotOrderable {
                column: column.name(),
            });
        }

        order.push(RawOrderTerm {
            column: column.name().to_owned(),
            direction,
        });
    }

    Ok(order)
}

/// Reads `select` against `columns`, preserving request order and deduplicating.
fn select(
    columns: &[&'static dyn ErasedColumn],
    requested: Vec<String>,
) -> Result<Vec<String>, Error> {
    let mut selected = Vec::with_capacity(requested.len());

    for name in requested {
        let Some(column) = find_col(columns, &name) else {
            return Err(Error::UnknownColumn {
                name,
                known: names(columns),
            });
        };
        let canonical = column.name().to_owned();
        if !selected.contains(&canonical) {
            selected.push(canonical);
        }
    }

    Ok(selected)
}

struct FilterLevelSeed<'a> {
    columns: &'a [&'static dyn ErasedColumn],
    limits: &'a QueryLimits,
    depth: usize,
}

impl<'de> serde::de::DeserializeSeed<'de> for FilterLevelSeed<'_> {
    type Value = Result<Vec<RawFilter>, Error>;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        if self.depth > self.limits.max_filter_depth {
            deserializer.deserialize_any(serde::de::IgnoredAny)?;
            return Ok(Err(Error::Depth));
        }
        deserializer.deserialize_map(FilterLevelVisitor {
            columns: self.columns,
            limits: self.limits,
            depth: self.depth,
        })
    }
}

struct FilterLevelVisitor<'a> {
    columns: &'a [&'static dyn ErasedColumn],
    limits: &'a QueryLimits,
    depth: usize,
}

impl<'de> Visitor<'de> for FilterLevelVisitor<'_> {
    type Value = Result<Vec<RawFilter>, Error>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a filters object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut filters = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut rejected = None;

        while let Some(key) = map.next_key::<String>()? {
            if rejected.is_some() {
                map.next_value::<serde::de::IgnoredAny>()?;
                continue;
            }
            if seen.contains(&key) {
                rejected = Some(Error::DuplicateKey { key });
                map.next_value::<serde::de::IgnoredAny>()?;
                continue;
            }
            seen.push(key.clone());

            let classified = match classify(self.columns, &key) {
                Ok(classified) => classified,
                Err(error) => {
                    rejected = Some(error);
                    map.next_value::<serde::de::IgnoredAny>()?;
                    continue;
                }
            };

            match classified {
                Key::Group(combinator) => {
                    let items = map.next_value_seed(FilterGroupSeed {
                        columns: self.columns,
                        limits: self.limits,
                        depth: self.depth + 1,
                    })?;
                    let mut children = Vec::with_capacity(items.len());
                    for item in items {
                        match item {
                            Ok(level) => match level.len() {
                                0 => {
                                    rejected = Some(Error::EmptyGroup { combinator });
                                    break;
                                }
                                1 => children.extend(level),
                                _ => children.push(RawFilter::Group(RawGroup {
                                    combinator: Combinator::And,
                                    filters: level,
                                })),
                            },
                            Err(error) => {
                                rejected = Some(error);
                                break;
                            }
                        }
                    }
                    if rejected.is_none() {
                        if children.is_empty() {
                            rejected = Some(Error::EmptyGroup { combinator });
                        } else {
                            match combinator {
                                Combinator::And => filters.extend(children),
                                Combinator::Or => filters.push(RawFilter::Group(RawGroup {
                                    combinator: Combinator::Or,
                                    filters: children,
                                })),
                            }
                        }
                    }
                }
                Key::Leaf {
                    column,
                    operator,
                    suffixed,
                } => {
                    let val = map.next_value::<Value>()?;
                    match leaf(column, operator, suffixed, &val, self.limits) {
                        Ok(filter) => filters.push(filter),
                        Err(error) => rejected = Some(error),
                    }
                }
            }
        }

        Ok(match rejected {
            Some(error) => Err(error),
            None => Ok(filters),
        })
    }
}

struct FilterGroupSeed<'a> {
    columns: &'a [&'static dyn ErasedColumn],
    limits: &'a QueryLimits,
    depth: usize,
}

impl<'de> serde::de::DeserializeSeed<'de> for FilterGroupSeed<'_> {
    type Value = Vec<Result<Vec<RawFilter>, Error>>;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(FilterGroupVisitor {
            columns: self.columns,
            limits: self.limits,
            depth: self.depth,
        })
    }
}

struct FilterGroupVisitor<'a> {
    columns: &'a [&'static dyn ErasedColumn],
    limits: &'a QueryLimits,
    depth: usize,
}

impl<'de> Visitor<'de> for FilterGroupVisitor<'_> {
    type Value = Vec<Result<Vec<RawFilter>, Error>>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an array of filter objects")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(item) = seq.next_element_seed(FilterLevelSeed {
            columns: self.columns,
            limits: self.limits,
            depth: self.depth,
        })? {
            out.push(item);
        }
        Ok(out)
    }
}

/// What a filter key means, tried in order: the whole key as a column, then a combinator, then the last `__` split.
enum Key {
    Group(Combinator),
    Leaf {
        column: &'static dyn ErasedColumn,
        operator: FilterOperator,
        /// Whether the key spelled the operator out, which decides whether `null` may stand for `is_null`.
        suffixed: bool,
    },
}

fn classify(columns: &[&'static dyn ErasedColumn], key: &str) -> Result<Key, Error> {
    if let Some(column) = find_col(columns, key) {
        return Ok(Key::Leaf {
            column,
            operator: FilterOperator::Eq,
            suffixed: false,
        });
    }

    match key {
        "and" => return Ok(Key::Group(Combinator::And)),
        "or" => return Ok(Key::Group(Combinator::Or)),
        _ => {}
    }

    let Some((name, suffix)) = key.rsplit_once("__") else {
        return Err(Error::UnknownColumn {
            name: key.to_owned(),
            known: names(columns),
        });
    };

    let Some(column) = find_col(columns, name) else {
        return Err(Error::UnknownColumn {
            name: name.to_owned(),
            known: names(columns),
        });
    };

    let Some(operator) = FilterOperator::from_name(suffix) else {
        return Err(Error::UnknownOperator {
            name: suffix.to_owned(),
        });
    };

    Ok(Key::Leaf {
        column,
        operator,
        suffixed: true,
    })
}

fn names(columns: &[&'static dyn ErasedColumn]) -> Vec<&'static str> {
    columns.iter().map(|column| column.name()).collect()
}

fn leaf(
    column: &'static dyn ErasedColumn,
    operator: FilterOperator,
    suffixed: bool,
    value: &Value,
    limits: &QueryLimits,
) -> Result<RawFilter, Error> {
    let name = column.name();
    let pg_type = column.pg_type();

    if !operator.is_nullary() && !column.query_ops().contains(&operator) {
        return Err(Error::OperatorNotAllowed {
            column: name,
            operator,
            allowed: column.query_ops(),
        });
    }

    let operand = match operator {
        FilterOperator::IsNull | FilterOperator::IsNotNull => {
            if *value != Value::Bool(true) {
                return Err(Error::NotTrue { operator });
            }

            Operand::None
        }
        // A bare key with `null` means `is_null`; spelling out `eq` does not, so a cleared column has one spelling.
        FilterOperator::Eq if value.is_null() => {
            if suffixed {
                return Err(Error::NullNotAllowed { column: name });
            }

            return Ok(RawFilter::Leaf(RawLeaf {
                column: name.to_owned(),
                operator: FilterOperator::IsNull,
                operand: Operand::None,
            }));
        }
        FilterOperator::Neq if value.is_null() => {
            return Ok(RawFilter::Leaf(RawLeaf {
                column: name.to_owned(),
                operator: FilterOperator::IsNotNull,
                operand: Operand::None,
            }));
        }
        FilterOperator::Between | FilterOperator::NotBetween => {
            let Some(items) = value.as_array() else {
                return Err(Error::WrongShape {
                    operator,
                    expected: "two values",
                    actual: value::describe(value).to_owned(),
                });
            };
            if items.len() != 2 {
                return Err(Error::WrongShape {
                    operator,
                    expected: "two values",
                    actual: format!("{} values", items.len()),
                });
            }

            let low = column.decode_json_scalar(&items[0])?;
            let high = column.decode_json_scalar(&items[1])?;

            Operand::Two(low, high)
        }
        FilterOperator::Any | FilterOperator::NotAny => {
            if value::is_array(pg_type) {
                return Err(Error::ArrayAny { column: name });
            }

            list(column, operator, value, limits)?
        }
        FilterOperator::Overlaps
        | FilterOperator::NotOverlaps
        | FilterOperator::ContainsAll
        | FilterOperator::NotContainsAll => {
            if !value::is_array(pg_type) {
                return Err(Error::ArrayRequired {
                    column: name,
                    operator,
                });
            }

            list(column, operator, value, limits)?
        }
        FilterOperator::Contains | FilterOperator::NotContains => {
            if value::is_array(pg_type) {
                Operand::One(column.decode_json_elem(value)?)
            } else if value::is_text(pg_type) {
                Operand::One(column.decode_json_scalar(value)?)
            } else {
                return Err(Error::ArrayRequired {
                    column: name,
                    operator,
                });
            }
        }
        FilterOperator::Like
        | FilterOperator::ILike
        | FilterOperator::NotLike
        | FilterOperator::NotILike
        | FilterOperator::StartsWith
        | FilterOperator::EndsWith
        | FilterOperator::NotStartsWith
        | FilterOperator::NotEndsWith => {
            if !value::is_text(pg_type) {
                return Err(Error::TextRequired {
                    column: name,
                    operator,
                });
            }
            Operand::One(column.decode_json_scalar(value)?)
        }
        _ => Operand::One(column.decode_json_scalar(value)?),
    };

    Ok(RawFilter::Leaf(RawLeaf {
        column: name.to_owned(),
        operator,
        operand,
    }))
}

fn list(
    column: &'static dyn ErasedColumn,
    operator: FilterOperator,
    value: &Value,
    limits: &QueryLimits,
) -> Result<Operand, Error> {
    let (values, len) = column.decode_json_list(operator, value)?;

    if len == 0 {
        return Err(Error::EmptyList { operator });
    }
    if len > limits.max_list_len {
        return Err(Error::ListTooLong { operator, len });
    }

    Ok(Operand::List { values, len })
}
