//! The generic query, insert, patch and delete operations behind the CRUD routes.

use crate::api::ApiError;
use crate::api::ApiResult;
use crate::db::Combinator;
use crate::db::DeleteExecutor;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
use crate::db::FilterOperator;
use crate::db::InsertExecutor;
use crate::db::InsertRow;
use crate::db::MergeExecutor;
use crate::db::MergeLimits;
use crate::db::MergeOutcome;
use crate::db::MergeRow;
use crate::db::Operand;
use crate::db::PatchExecutor;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::Query;
use crate::db::QueryExecutor;
use crate::db::QueryGraph;
use crate::db::QueryLimits;
use crate::db::Queryable;
use crate::db::RawFilter;
use garde::Validate;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The largest page a query endpoint returns when the request names no `limit`.
pub const DEFAULT_LIMIT: u32 = 1000;

/// The one URL parameter a query endpoint accepts.
#[derive(Debug, serde::Deserialize)]
pub struct ListParams {
    pub q: Option<String>,
}

fn base64_sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(26 + (byte - b'a')),
        b'0'..=b'9' => Some(52 + (byte - b'0')),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// Decodes `?q=`: empty -> `"{}"`, `{...}` -> raw JSON, otherwise Base64/Base64Url UTF-8 JSON.
pub fn decode_query_wire_param(q: &str) -> ApiResult<String> {
    let trimmed = q.trim();
    if trimmed.is_empty() {
        return Ok("{}".to_owned());
    }
    if trimmed.starts_with('{') {
        return Ok(trimmed.to_owned());
    }

    let cleaned = trimmed.trim_end_matches('=');
    if cleaned.len() % 4 == 1 {
        return Err(ApiError::bad_request("invalid Base64 length in `q`"));
    }

    let mut sextets = Vec::with_capacity(cleaned.len());
    for byte in cleaned.bytes() {
        let val = base64_sextet(byte).ok_or_else(|| {
            ApiError::bad_request(format!(
                "invalid Base64 character `{}` in `q`",
                byte as char
            ))
        })?;
        sextets.push(val);
    }

    let mut bytes = Vec::with_capacity((sextets.len() * 3) / 4);
    for chunk in sextets.chunks(4) {
        let a = chunk[0];
        let b = chunk[1];
        bytes.push((a << 2) | (b >> 4));
        if chunk.len() >= 3 {
            let c = chunk[2];
            bytes.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk.len() >= 4 {
                let d = chunk[3];
                bytes.push(((c & 0x03) << 6) | d);
            }
        }
    }

    String::from_utf8(bytes)
        .map_err(|_| ApiError::bad_request("Base64-decoded `q` payload is not valid UTF-8"))
}

/// Parses the query payload against a single-table graph and applies the default page size.
pub fn parse_query<M: Queryable>(q: Option<&str>) -> ApiResult<Query<M>> {
    parse_query_with_limit(q, DEFAULT_LIMIT)
}

/// Parses the query payload and applies `default_limit` when `limit` is omitted.
pub fn parse_query_with_limit<M: Queryable>(
    q: Option<&str>,
    default_limit: u32,
) -> ApiResult<Query<M>> {
    let graph = QueryGraph::for_model::<M>();
    let limits = QueryLimits {
        default_limit,
        ..QueryLimits::default()
    };
    parse_query_with_graph(q, &graph, &limits)
}

/// Parses the query payload, validating `select` and `include` against `graph` and `limits`.
pub fn parse_query_with_graph<M: Queryable>(
    q: Option<&str>,
    graph: &QueryGraph,
    limits: &QueryLimits,
) -> ApiResult<Query<M>> {
    let json = decode_query_wire_param(q.unwrap_or(""))?;
    let mut query = Query::<M>::parse_with(&json, graph, limits)?;

    if query.limit_val().is_none() {
        query.set_limit(Some(limits.default_limit));
    }

    Ok(query)
}

pub async fn query<M>(
    db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    query: Query<M>,
) -> ApiResult<Vec<M>>
where
    M: Queryable + Serialize + Send + Unpin + crate::db::FromDbRow,
{
    let rows = query.fetch_all(db).await?;

    Ok(rows)
}

pub async fn query_projections<M>(
    db: &impl QueryExecutor<Dialect: crate::db::SupportsQuery<M>>,
    query: Query<M>,
    graph: &QueryGraph,
    limits: &QueryLimits,
) -> ApiResult<Vec<M::Select>>
where
    M: Queryable,
    M::Select: Serialize + Send + Unpin,
{
    let rows = query
        .plan_projections(db, graph, limits)?
        .execute(db)
        .await?;

    Ok(rows)
}

pub async fn insert<P>(db: &impl InsertExecutor<P>, entries: Vec<P>) -> ApiResult<Vec<P::Key>>
where
    P: InsertRow + DeserializeOwned + Validate,
    P::Key: Serialize,
    <P as Validate>::Context: Default,
{
    if entries.is_empty() {
        return Err(ApiError::bad_request(
            "an insert batch needs at least one entry",
        ));
    }

    for entry in &entries {
        entry.validate()?;
    }

    let keys = crate::db::InsertQuery::new(entries).execute(db).await?;

    Ok(keys)
}

pub async fn patch<P>(db: &impl PatchExecutor<P>, entries: Vec<P>) -> ApiResult<Vec<P::Result>>
where
    P: PatchRow + DeserializeOwned + Validate,
    <P as Validate>::Context: Default,
{
    patch_with_limits(db, entries, PatchLimits::default()).await
}

pub async fn patch_with_limits<P>(
    db: &impl PatchExecutor<P>,
    entries: Vec<P>,
    limits: PatchLimits,
) -> ApiResult<Vec<P::Result>>
where
    P: PatchRow + DeserializeOwned + Validate,
    <P as Validate>::Context: Default,
{
    crate::db::check_patch_preconditions(&entries, limits)?;
    for entry in &entries {
        entry.validate()?;
    }

    let results = crate::db::PatchQuery::new(entries)
        .with_limits(limits)
        .execute(db)
        .await?;

    Ok(results)
}

pub async fn merge<P>(
    db: &impl MergeExecutor<P>,
    entries: Vec<P>,
) -> ApiResult<Vec<MergeOutcome<P::Result>>>
where
    P: MergeRow + DeserializeOwned + Validate,
    <P as Validate>::Context: Default,
{
    merge_with_limits(db, entries, MergeLimits::default()).await
}

pub async fn merge_with_limits<P>(
    db: &impl MergeExecutor<P>,
    entries: Vec<P>,
    limits: MergeLimits,
) -> ApiResult<Vec<MergeOutcome<P::Result>>>
where
    P: MergeRow + DeserializeOwned + Validate,
    <P as Validate>::Context: Default,
{
    crate::db::check_merge_preconditions(&entries, limits)?;
    for entry in &entries {
        entry.validate()?;
    }

    let outcomes = crate::db::MergeQuery::new(entries)
        .with_limits(limits)
        .execute(db)
        .await?;

    Ok(outcomes)
}

pub async fn delete<K>(db: &impl DeleteExecutor<K>, keys: Vec<K>) -> ApiResult<Vec<K::Key>>
where
    K: DeleteKey + DeserializeOwned + Serialize,
{
    delete_with_limits(db, keys, DeleteLimits::default()).await
}

pub async fn delete_with_limits<K>(
    db: &impl DeleteExecutor<K>,
    keys: Vec<K>,
    limits: DeleteLimits,
) -> ApiResult<Vec<K::Key>>
where
    K: DeleteKey + DeserializeOwned + Serialize,
{
    crate::db::check_delete_preconditions(&keys, limits)?;

    let deleted = crate::db::DeleteQuery::new(keys)
        .with_limits(limits)
        .execute(db)
        .await?;

    Ok(deleted)
}

/// Reads `eq` and `any` filter values for `column` from the top-level `AND` part of the filter tree.
pub fn filter_values<T: DeserializeOwned>(
    filters: &[RawFilter],
    column: &str,
) -> ApiResult<Option<Vec<T>>> {
    let mut values = Vec::new();
    let mut found = false;

    collect_column_values(filters, column, false, &mut values, &mut found)?;

    if found && values.is_empty() {
        return Err(ApiError::bad_request(format!(
            "filter on `{column}` has no value"
        )));
    }

    if found { Ok(Some(values)) } else { Ok(None) }
}

fn collect_column_values<T: DeserializeOwned>(
    filters: &[RawFilter],
    column: &str,
    under_or: bool,
    values: &mut Vec<T>,
    found: &mut bool,
) -> ApiResult<()> {
    for filter in filters {
        match filter {
            RawFilter::Leaf(leaf) => {
                if leaf.column != column {
                    continue;
                }
                if under_or {
                    return Err(ApiError::bad_request(format!(
                        "filter on `{column}` cannot appear under `or`"
                    )));
                }

                *found = true;

                match leaf.operator {
                    FilterOperator::Eq => {
                        let value = leaf.operand.value().ok_or_else(|| {
                            ApiError::bad_request(format!("filter on `{column}` has no value"))
                        })?;

                        values.push(deserialize(value.as_json(), column)?);
                    }
                    FilterOperator::Any => {
                        let raw_values = match &leaf.operand {
                            Operand::List { values, .. } => values.as_json(),
                            _ => {
                                return Err(ApiError::bad_request(format!(
                                    "`any` filter on `{column}` needs a list"
                                )));
                            }
                        };
                        let raw_values = raw_values.as_array().ok_or_else(|| {
                            ApiError::bad_request(format!(
                                "`any` filter on `{column}` needs a list"
                            ))
                        })?;

                        for value in raw_values {
                            values.push(deserialize(value.clone(), column)?);
                        }
                    }
                    _ => {
                        return Err(ApiError::bad_request(format!(
                            "filter on `{column}` must use `eq` or `any`"
                        )));
                    }
                }
            }
            RawFilter::Group(group) => {
                let under_or = under_or || group.combinator == Combinator::Or;

                collect_column_values(&group.filters, column, under_or, values, found)?;
            }
        }
    }

    Ok(())
}

fn deserialize<T: DeserializeOwned>(value: serde_json::Value, column: &str) -> ApiResult<T> {
    serde_json::from_value(value).map_err(|error| {
        ApiError::bad_request(format!("invalid filter value for `{column}`: {error}"))
    })
}
