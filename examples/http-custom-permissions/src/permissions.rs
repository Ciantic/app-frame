use crate::auth::UserSession;
use crate::models::Building;
use crate::models::BuildingDelete;
use crate::models::BuildingId;
use crate::models::BuildingInsert;
use crate::models::BuildingPatch;
use crate::models::Estate;
use crate::models::EstateDelete;
use crate::models::EstateId;
use crate::models::EstatePatch;
use crate::router::RequestState;
use dbkit::Db;
use httpkit::ApiError;
use httpkit::ApiResult;
use httpkit::FromState;
use httpkit::QueryAuthContext;
use httpkit::QueryAuthorizer;
use httpkit::RowAuthorizer;
use httpkit::filter_values;
use httpkit::http::BoxFuture;
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default)]
pub struct MembershipPolicy;

async fn require_estate_members(
    db: &Db,
    user_id: Uuid,
    estate_ids: impl IntoIterator<Item = Uuid>,
) -> ApiResult<()> {
    let unique: Vec<Uuid> = estate_ids
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if unique.is_empty() {
        return Ok(());
    }

    let matched: i64 = sqlx::query_scalar(
        r#"select count(*) from "estate_member"
        where "user_id" = $1 and "estate_id" = any($2)"#,
    )
    .bind(user_id)
    .bind(&unique)
    .fetch_one(db)
    .await
    .map_err(ApiError::from)?;

    if matched as usize == unique.len() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

async fn require_building_access(
    db: &Db,
    user_id: Uuid,
    building_ids: impl IntoIterator<Item = Uuid>,
) -> ApiResult<()> {
    let unique: Vec<Uuid> = building_ids
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if unique.is_empty() {
        return Ok(());
    }

    let matched: i64 = sqlx::query_scalar(
        r#"select count(distinct b."id")
        from "building" b
        where b."id" = any($2)
          and (
              exists(
                  select 1 from "building_member" bm
                  where bm."user_id" = $1 and bm."building_id" = b."id"
              )
              or exists(
                  select 1 from "estate_member" em
                  where em."user_id" = $1 and em."estate_id" = b."estate_id"
              )
          )"#,
    )
    .bind(user_id)
    .bind(&unique)
    .fetch_one(db)
    .await
    .map_err(ApiError::from)?;

    if matched as usize == unique.len() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

async fn member_estate_ids(db: &Db, user_id: Uuid) -> ApiResult<Vec<EstateId>> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar(r#"select "estate_id" from "estate_member" where "user_id" = $1"#)
            .bind(user_id)
            .fetch_all(db)
            .await
            .map_err(ApiError::from)?;

    Ok(ids.into_iter().map(EstateId).collect())
}

async fn accessible_building_ids(db: &Db, user_id: Uuid) -> ApiResult<Vec<BuildingId>> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"select distinct b."id"
        from "building" b
        where exists(
            select 1 from "building_member" bm
            where bm."user_id" = $1 and bm."building_id" = b."id"
        ) or exists(
            select 1 from "estate_member" em
            where em."user_id" = $1 and em."estate_id" = b."estate_id"
        )"#,
    )
    .bind(user_id)
    .fetch_all(db)
    .await
    .map_err(ApiError::from)?;

    Ok(ids.into_iter().map(BuildingId).collect())
}

impl QueryAuthorizer<RequestState, Estate> for MembershipPolicy {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        ctx: QueryAuthContext<'a, Estate>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            let session: &UserSession = FromState::from_state(state);

            if let Some(ids) = filter_values::<Uuid>(ctx.query.filter_nodes(), "id")? {
                return require_estate_members(db, session.user_id, ids).await;
            }

            let allowed = member_estate_ids(db, session.user_id).await?;
            let filter = if allowed.is_empty() {
                Estate::columns().id.eq(EstateId(Uuid::nil()))
            } else {
                Estate::columns().id.any(allowed)
            };
            ctx.query.push_filter(filter);
            Ok(())
        })
    }
}

impl RowAuthorizer<RequestState, EstatePatch> for MembershipPolicy {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [EstatePatch],
        _scope: &'static str,
        _action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            let session: &UserSession = FromState::from_state(state);
            require_estate_members(db, session.user_id, entries.iter().map(|entry| entry.id.0))
                .await
        })
    }
}

impl RowAuthorizer<RequestState, EstateDelete> for MembershipPolicy {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [EstateDelete],
        _scope: &'static str,
        _action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            let session: &UserSession = FromState::from_state(state);
            require_estate_members(db, session.user_id, entries.iter().map(|entry| entry.id.0))
                .await
        })
    }
}

impl QueryAuthorizer<RequestState, Building> for MembershipPolicy {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        ctx: QueryAuthContext<'a, Building>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            let session: &UserSession = FromState::from_state(state);

            if let Some(estate_ids) = filter_values::<Uuid>(ctx.query.filter_nodes(), "estate_id")?
            {
                return require_estate_members(db, session.user_id, estate_ids).await;
            }

            let allowed = accessible_building_ids(db, session.user_id).await?;
            let filter = if allowed.is_empty() {
                Building::columns().id.eq(BuildingId(Uuid::nil()))
            } else {
                Building::columns().id.any(allowed)
            };
            ctx.query.push_filter(filter);
            Ok(())
        })
    }
}

impl RowAuthorizer<RequestState, BuildingInsert> for MembershipPolicy {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [BuildingInsert],
        _scope: &'static str,
        _action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            let session: &UserSession = FromState::from_state(state);
            require_estate_members(
                db,
                session.user_id,
                entries.iter().map(|entry| entry.estate_id.0),
            )
            .await
        })
    }
}

impl RowAuthorizer<RequestState, BuildingPatch> for MembershipPolicy {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [BuildingPatch],
        _scope: &'static str,
        _action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            let session: &UserSession = FromState::from_state(state);
            require_building_access(db, session.user_id, entries.iter().map(|entry| entry.id.0))
                .await?;
            require_estate_members(
                db,
                session.user_id,
                entries
                    .iter()
                    .filter_map(|entry| entry.estate_id.as_set().map(|id| id.0)),
            )
            .await
        })
    }
}

impl RowAuthorizer<RequestState, BuildingDelete> for MembershipPolicy {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [BuildingDelete],
        _scope: &'static str,
        _action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            let session: &UserSession = FromState::from_state(state);
            require_building_access(db, session.user_id, entries.iter().map(|entry| entry.id.0))
                .await
        })
    }
}
