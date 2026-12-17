use super::Policy;
use super::Resource;
use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::BoxFuture;
use appframe::api::Middleware;
use appframe::crud::DeleteAuthorizer;
use appframe::crud::InsertAuthorizer;
use appframe::crud::PatchAuthorizer;
use appframe::crud::QueryAuthContext;
use appframe::crud::QueryAuthorizer;
use appframe::db::Db;
use appframe::db::Deletable;
use appframe::db::InsertRow;
use appframe::db::Insertable;
use appframe::db::PatchRow;
use appframe::db::Patchable;
use appframe::db::Queryable;
use appframe::state::FromState;
use appframe::state::HasAuth;
use sqlx::AssertSqlSafe;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub struct State<P> {
    db: Db,
    pub user_id: Uuid,
    policy: std::marker::PhantomData<P>,
}
impl<P> FromState<Db> for State<P> {
    fn from_state(&self) -> &Db {
        &self.db
    }
}
impl<P> HasAuth for State<P> {
    type Auth = Self;

    fn auth(&self) -> &Self {
        self
    }
}

pub fn middleware<P: Policy, S: Send + Sync + 'static>(
    context: fn(S) -> (PgPool, Uuid),
) -> Middleware<S, State<P>> {
    Middleware::from_fn(move |next| {
        Arc::new(move |state: S, req| {
            let next = next.clone();
            let (pool, user_id) = context(state);
            Box::pin(async move {
                Db::from(pool)
                    .transaction(move |tx| async move {
                        sqlx::query("SELECT set_config($1,$2,true)")
                            .bind(format!("{}.user_id", P::SCHEMA))
                            .bind(user_id.to_string())
                            .execute(&tx)
                            .await?;
                        sqlx::query(AssertSqlSafe(format!("SET LOCAL ROLE {}", P::CRUD)))
                            .execute(&tx)
                            .await?;
                        next(
                            State {
                                db: tx,
                                user_id,
                                policy: std::marker::PhantomData,
                            },
                            req,
                        )
                        .await
                    })
                    .await
                    .map_err(|err: ApiError| {
                        if let ApiError::Internal { source } = &err
                            && let Some(sqlx::Error::Database(db)) =
                                source.downcast_ref::<sqlx::Error>()
                            && db.code().as_deref() == Some("42501")
                        {
                            return ApiError::Forbidden;
                        }
                        err
                    })
            })
        })
    })
}
impl<M: Queryable, P: Policy + Resource<M>> QueryAuthorizer<State<P>, M> for State<P> {
    fn authorize<'a>(
        &'a self,
        _: &'a State<P>,
        _: QueryAuthContext<'a, M>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl<M: Deletable, P: Policy + Resource<M>> DeleteAuthorizer<State<P>, M> for State<P> {
    fn authorize<'a>(
        &'a self,
        _: &'a State<P>,
        _: &'a [M::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl<M: Patchable, P: Policy + Resource<M>> PatchAuthorizer<State<P>, M> for State<P> {
    fn authorize<'a>(
        &'a self,
        _: &'a State<P>,
        entries: &'a [M::Patch],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let columns = M::Patch::patch_columns();
        let forbidden = entries.iter().any(|entry| {
            columns
                .iter()
                .zip(entry.cell_presences())
                .any(|(column, present)| present && !P::PATCH.contains(&column.name))
        });
        Box::pin(async move {
            if forbidden {
                Err(ApiError::Forbidden)
            } else {
                Ok(())
            }
        })
    }
}

impl<M: Insertable, P: Policy + Resource<M>> InsertAuthorizer<State<P>, M> for State<P> {
    fn authorize<'a>(
        &'a self,
        _: &'a State<P>,
        entries: &'a [M::Insert],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let forbidden = entries.iter().any(|entry| {
            entry
                .columns()
                .iter()
                .any(|col| !P::INSERT.contains(&col.column))
        });
        Box::pin(async move {
            if forbidden {
                Err(ApiError::Forbidden)
            } else {
                Ok(())
            }
        })
    }
}
