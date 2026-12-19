use crate::auth::UserSession;
use crate::models::Building;
use crate::models::BuildingId;
use crate::models::Estate;
use crate::models::EstateId;
use crate::router::RequestState;
use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::BoxFuture;
use appframe::crud::DeleteAuthorizer;
use appframe::crud::InsertAuthorizer;
use appframe::crud::PatchAuthorizer;
use appframe::crud::QueryAuthContext;
use appframe::crud::QueryAuthorizer;
use appframe::crud::filter_values;
use appframe::db::Db;
use appframe::db::DbArguments;
use appframe::db::DbCodec;
use appframe::db::Deletable;
use appframe::db::Dialect;
use appframe::db::Insertable;
use appframe::db::Patchable;
use appframe::state::FromState;
use std::collections::HashSet;
use uuid::Uuid;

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

    let mut args = DbArguments::for_dialect(db.dialect());
    user_id.bind_db(&mut args).map_err(ApiError::from)?;
    let sql = match db.dialect() {
        Dialect::Postgres => {
            Uuid::bind_list_refs(unique.iter(), &mut args).map_err(ApiError::from)?;
            r#"select count(*) as "cnt" from "estate_member"
               where "user_id" = $1 and "estate_id" = any($2)"#
                .to_owned()
        }
        Dialect::Sqlite => {
            Uuid::bind_list_refs(unique.iter(), &mut args).map_err(ApiError::from)?;
            let ph = vec!["?"; unique.len()].join(", ");
            format!(
                r#"select count(*) as "cnt" from "estate_member"
                   where "user_id" = ? and "estate_id" in ({ph})"#
            )
        }
    };
    let row = db.fetch_one_raw(sql, args).await.map_err(ApiError::from)?;
    let matched = i64::decode_db(&row, "cnt").map_err(ApiError::from)?;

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

    let mut args = DbArguments::for_dialect(db.dialect());
    let sql = match db.dialect() {
        Dialect::Postgres => {
            user_id.bind_db(&mut args).map_err(ApiError::from)?;
            Uuid::bind_list_refs(unique.iter(), &mut args).map_err(ApiError::from)?;
            r#"select count(distinct b."id") as "cnt"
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
              )"#
            .to_owned()
        }
        Dialect::Sqlite => {
            Uuid::bind_list_refs(unique.iter(), &mut args).map_err(ApiError::from)?;
            user_id.bind_db(&mut args).map_err(ApiError::from)?;
            user_id.bind_db(&mut args).map_err(ApiError::from)?;
            let ph = vec!["?"; unique.len()].join(", ");
            format!(
                r#"select count(distinct b."id") as "cnt"
                from "building" b
                where b."id" in ({ph})
                  and (
                      exists(
                          select 1 from "building_member" bm
                          where bm."user_id" = ? and bm."building_id" = b."id"
                      )
                      or exists(
                          select 1 from "estate_member" em
                          where em."user_id" = ? and em."estate_id" = b."estate_id"
                      )
                  )"#
            )
        }
    };
    let row = db.fetch_one_raw(sql, args).await.map_err(ApiError::from)?;
    let matched = i64::decode_db(&row, "cnt").map_err(ApiError::from)?;

    if matched as usize == unique.len() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

async fn member_estate_ids(db: &Db, user_id: Uuid) -> ApiResult<Vec<EstateId>> {
    let mut args = DbArguments::for_dialect(db.dialect());
    user_id.bind_db(&mut args).map_err(ApiError::from)?;
    let sql = match db.dialect() {
        Dialect::Postgres => r#"select "estate_id" from "estate_member" where "user_id" = $1"#,
        Dialect::Sqlite => r#"select "estate_id" from "estate_member" where "user_id" = ?"#,
    };
    let rows = db
        .fetch_all_raw(sql.to_owned(), args)
        .await
        .map_err(ApiError::from)?;
    let mut ids = Vec::with_capacity(rows.len());
    for row in &rows {
        ids.push(EstateId(
            Uuid::decode_db(row, "estate_id").map_err(ApiError::from)?,
        ));
    }
    Ok(ids)
}

async fn accessible_building_ids(db: &Db, user_id: Uuid) -> ApiResult<Vec<BuildingId>> {
    let mut args = DbArguments::for_dialect(db.dialect());
    let sql = match db.dialect() {
        Dialect::Postgres => {
            user_id.bind_db(&mut args).map_err(ApiError::from)?;
            r#"select distinct b."id"
            from "building" b
            where exists(
                select 1 from "building_member" bm
                where bm."user_id" = $1 and bm."building_id" = b."id"
            ) or exists(
                select 1 from "estate_member" em
                where em."user_id" = $1 and em."estate_id" = b."estate_id"
            )"#
        }
        Dialect::Sqlite => {
            user_id.bind_db(&mut args).map_err(ApiError::from)?;
            user_id.bind_db(&mut args).map_err(ApiError::from)?;
            r#"select distinct b."id"
            from "building" b
            where exists(
                select 1 from "building_member" bm
                where bm."user_id" = ? and bm."building_id" = b."id"
            ) or exists(
                select 1 from "estate_member" em
                where em."user_id" = ? and em."estate_id" = b."estate_id"
            )"#
        }
    };
    let rows = db
        .fetch_all_raw(sql.to_owned(), args)
        .await
        .map_err(ApiError::from)?;
    let mut ids = Vec::with_capacity(rows.len());
    for row in &rows {
        ids.push(BuildingId(
            Uuid::decode_db(row, "id").map_err(ApiError::from)?,
        ));
    }
    Ok(ids)
}

impl QueryAuthorizer<RequestState, Estate> for UserSession {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        ctx: QueryAuthContext<'a, Estate>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);

            if let Some(ids) = filter_values::<Uuid>(ctx.query.filter_nodes(), "id")? {
                return require_estate_members(db, self.user_id, ids).await;
            }

            let allowed = member_estate_ids(db, self.user_id).await?;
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

impl PatchAuthorizer<RequestState, Estate> for UserSession {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [<Estate as Patchable>::Patch],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            require_estate_members(db, self.user_id, entries.iter().map(|entry| entry.id.0)).await
        })
    }
}

impl DeleteAuthorizer<RequestState, Estate> for UserSession {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [<Estate as Deletable>::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            require_estate_members(db, self.user_id, entries.iter().map(|entry| entry.id.0)).await
        })
    }
}

impl QueryAuthorizer<RequestState, Building> for UserSession {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        ctx: QueryAuthContext<'a, Building>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);

            if let Some(estate_ids) = filter_values::<Uuid>(ctx.query.filter_nodes(), "estate_id")?
            {
                return require_estate_members(db, self.user_id, estate_ids).await;
            }

            let allowed = accessible_building_ids(db, self.user_id).await?;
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

impl InsertAuthorizer<RequestState, Building> for UserSession {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [<Building as Insertable>::Insert],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            require_estate_members(
                db,
                self.user_id,
                entries.iter().map(|entry| entry.estate_id.0),
            )
            .await
        })
    }
}

impl PatchAuthorizer<RequestState, Building> for UserSession {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [<Building as Patchable>::Patch],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            require_building_access(db, self.user_id, entries.iter().map(|entry| entry.id.0))
                .await?;
            require_estate_members(
                db,
                self.user_id,
                entries
                    .iter()
                    .filter_map(|entry| entry.estate_id.as_set().map(|id| id.0)),
            )
            .await
        })
    }
}

impl DeleteAuthorizer<RequestState, Building> for UserSession {
    fn authorize<'a>(
        &'a self,
        state: &'a RequestState,
        entries: &'a [<Building as Deletable>::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let db: &Db = FromState::from_state(state);
            require_building_access(db, self.user_id, entries.iter().map(|entry| entry.id.0)).await
        })
    }
}
