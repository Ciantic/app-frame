//! The generic query, insert, patch and delete operations behind the CRUD routes.

use crate::ApiError;
use crate::ApiResult;
use dbkit::Column;
use dbkit::DeleteKey;
use dbkit::InsertRow;
use dbkit::PatchRow;
use dbkit::Query;
use garde::Validate;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::FromRow;
use sqlx::PgPool;
use sqlx::postgres::PgRow;

/// The largest page a query endpoint returns when the request names no `limit`.
pub const DEFAULT_LIMIT: u32 = 1000;

/// The one URL parameter a query endpoint accepts.
#[derive(Debug, serde::Deserialize)]
pub struct ListParams {
    pub q: Option<String>,
}

/// Parses the query payload, rejects projections and applies the default page size.
pub fn parse_query<C: Column>(q: Option<&str>) -> ApiResult<Query<C>> {
    parse_query_with_limit(q, DEFAULT_LIMIT)
}

/// Parses the query payload, rejects projections and applies `default_limit` when `limit` is omitted.
pub fn parse_query_with_limit<C: Column>(
    q: Option<&str>,
    default_limit: u32,
) -> ApiResult<Query<C>> {
    let mut query = Query::<C>::parse(q.unwrap_or("{}"))?;

    if query.select.is_some() {
        return Err(ApiError::bad_request(
            "`select` is not supported by this endpoint",
        ));
    }

    if query.limit.is_none() {
        query.limit = Some(default_limit);
    }

    Ok(query)
}

pub async fn query<C>(pool: &PgPool, query: Query<C>) -> ApiResult<Vec<C::Model>>
where
    C: Column,
    C::Model: Serialize + Send + Unpin + for<'r> FromRow<'r, PgRow>,
{
    let rows = query.build()?.fetch_all(pool).await?;

    Ok(rows)
}

pub async fn insert<P>(pool: &PgPool, entries: Vec<P>) -> ApiResult<Vec<P::Key>>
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

    let keys = dbkit::InsertQuery::new(entries).execute(pool).await?;

    Ok(keys)
}

pub async fn patch<P>(pool: &PgPool, entries: Vec<P>) -> ApiResult<()>
where
    P: PatchRow + DeserializeOwned + Validate,
    <P as Validate>::Context: Default,
{
    if entries.is_empty() {
        return Err(ApiError::bad_request(
            "a patch batch needs at least one entry",
        ));
    }

    for entry in &entries {
        entry.validate()?;
    }

    dbkit::PatchQuery::new(entries).execute(pool).await?;

    Ok(())
}

pub async fn delete<K>(pool: &PgPool, keys: Vec<K>) -> ApiResult<()>
where
    K: DeleteKey + DeserializeOwned + Serialize,
{
    if keys.is_empty() {
        return Err(ApiError::bad_request(
            "a delete batch needs at least one key",
        ));
    }

    dbkit::DeleteQuery::new(keys).execute(pool).await?;

    Ok(())
}
