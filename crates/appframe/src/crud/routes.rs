//! Generic CRUD route builders for `dbkit` models.

use crate::crud::ListParams;
use crate::crud::ops;
use crate::db::Db;
use crate::db::Deletable;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
use crate::db::InsertRow;
use crate::db::Insertable;
use crate::db::MergeLimits;
use crate::db::MergeRow;
use crate::db::Mergeable;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::Patchable;
use crate::db::Query;
use crate::db::QueryGraph;
use crate::db::QueryLimits;
use crate::db::Queryable;
use crate::http::ApiResult;
use crate::http::BoxFuture;
use crate::http::IntoRoute;
use crate::http::Method;
use crate::http::Middleware;
use crate::http::Request;
use crate::http::Response;
use crate::http::Route;
use crate::http::RouteMeta;
use crate::http::StatusCode;
use crate::http::Validated;
use crate::http::respond;
use crate::schema::QueryRouteSpec;
use crate::schema::Schema;
use crate::schema::SchemaExpr;
use crate::state::FromState;
use crate::state::HasAuth;
use crate::state::WithCtx;
use garde::Validate;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;

/// Marker for routes that dispatch authorization through the model's `*Authorizer<S>` trait.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelAuthorizer;

/// Marker for unauthenticated / public CRUD routes that skip model-level authorization.
#[derive(Debug, Clone, Copy, Default)]
pub struct Public;

/// Custom authorizer wrapper built by `.authorize(...)` on a CRUD route builder.
#[derive(Debug, Clone, Copy)]
pub struct FnAuthorizer<F>(pub F);

/// Inputs passed to `QueryAuthorizer::authorize` before query execution.
pub struct QueryAuthContext<'a, M: Queryable> {
    pub query: &'a mut Query<M>,
    pub graph: &'a QueryGraph,
    pub limits: &'a QueryLimits,
}

/// Authorization hook for `GET` query routes on model `M` with state `S`.
pub trait QueryAuthorizer<S, M: Queryable>: Send + Sync {
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        ctx: QueryAuthContext<'a, M>,
    ) -> BoxFuture<'a, ApiResult<()>>;

    fn update_meta(_meta: &mut RouteMeta, _graph: &QueryGraph) {}
}

/// Authorization hook for `POST` insert routes on model `M` with state `S`.
pub trait InsertAuthorizer<S, M: Insertable>: Send + Sync {
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        entries: &'a [M::Insert],
    ) -> BoxFuture<'a, ApiResult<()>>;

    fn update_meta(_meta: &mut RouteMeta) {}
}

/// Authorization hook for `PATCH` update routes on model `M` with state `S`.
pub trait PatchAuthorizer<S, M: Patchable>: Send + Sync {
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        entries: &'a [M::Patch],
    ) -> BoxFuture<'a, ApiResult<()>>;

    fn update_meta(_meta: &mut RouteMeta) {}
}

/// Authorization hook for `PUT` merge routes on model `M` with state `S`.
pub trait MergeAuthorizer<S, M: Mergeable>: Send + Sync {
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        entries: &'a [M::Merge],
    ) -> BoxFuture<'a, ApiResult<()>>;

    fn update_meta(_meta: &mut RouteMeta) {}
}

/// Authorization hook for `DELETE` routes on model `M` with state `S`.
pub trait DeleteAuthorizer<S, M: Deletable>: Send + Sync {
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        entries: &'a [M::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>>;

    fn update_meta(_meta: &mut RouteMeta) {}
}

/// Builder for a `GET` query route on a `Queryable` model `M`.
pub struct QueryRoute<M, A = ModelAuthorizer> {
    path: String,
    limits: QueryLimits,
    graph: Option<QueryGraph>,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates an authorized `GET` query route builder for `M`.
pub fn query_route<M: Queryable>(path: impl Into<String>) -> QueryRoute<M, ModelAuthorizer> {
    QueryRoute {
        path: path.into(),
        limits: QueryLimits {
            default_limit: ops::DEFAULT_LIMIT,
            ..QueryLimits::default()
        },
        graph: None,
        batchable: true,
        operation_id: None,
        authorizer: ModelAuthorizer,
        _marker: PhantomData,
    }
}

/// Creates an unauthenticated `GET` query route builder for `M`.
pub fn public_query_route<M: Queryable>(path: impl Into<String>) -> QueryRoute<M, Public> {
    QueryRoute {
        path: path.into(),
        limits: QueryLimits {
            default_limit: ops::DEFAULT_LIMIT,
            ..QueryLimits::default()
        },
        graph: None,
        batchable: true,
        operation_id: None,
        authorizer: Public,
        _marker: PhantomData,
    }
}

impl<M, A> QueryRoute<M, A> {
    pub fn default_limit(mut self, limit: u32) -> Self {
        self.limits.default_limit = limit;
        self
    }

    pub fn limits(mut self, limits: QueryLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn graph(mut self, graph: QueryGraph) -> Self {
        self.graph = Some(graph);
        self
    }

    pub fn not_batchable(mut self) -> Self {
        self.batchable = false;
        self
    }

    pub fn operation_id(mut self, operation_id: impl Into<String>) -> Self {
        self.operation_id = Some(operation_id.into());
        self
    }

    /// Replaces the route's authorizer with a closure over the parsed query input.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> QueryRoute<M, FnAuthorizer<F>>
    where
        M: Queryable,
        F: Fn(&S, &mut Query<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        QueryRoute {
            path: self.path,
            limits: self.limits,
            graph: self.graph,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: FnAuthorizer(authorize),
            _marker: PhantomData,
        }
    }

    fn build_base<S, DbIdx>(
        self,
    ) -> (
        Route<S, WithCtx<Validated<Query<M>>, S>>,
        QueryGraph,
        QueryLimits,
    )
    where
        M: Queryable,
        M::Select: Serialize + Send + Sync + Unpin,
        S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
        DbIdx: 'static,
    {
        let limits = self.limits;
        let effective_graph = self
            .graph
            .unwrap_or_else(|| QueryGraph::new().add_model::<M>());
        let spec = QueryRouteSpec::build::<M>(&effective_graph);

        let parse_graph = effective_graph.clone();
        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let params = respond::parse_query_params::<ListParams>(&req.query)?;
            let query =
                ops::parse_query_with_graph::<M>(params.q.as_deref(), &parse_graph, &limits)?;
            Ok(Validated(query))
        });

        let exec_graph = effective_graph.clone();
        let handle: crate::http::Handler<WithCtx<Validated<Query<M>>, S>> =
            Arc::new(move |w, _req| {
                let exec_graph = exec_graph.clone();
                Box::pin(async move {
                    let pool = FromState::<Db, DbIdx>::from_state(&w.inner);
                    match ops::query_projections::<M>(pool, w.ctx.0, &exec_graph, &limits).await {
                        Ok(rows) => Response::json(StatusCode::OK, &rows),
                        Err(error) => error.into_response(),
                    }
                })
            });

        let route = Route::new(Method::GET, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("query{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta.extra_schemas.extend(spec.all_schema_exprs());
                meta.query_route = Some(spec);
                meta
            });

        (route, effective_graph, limits)
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for QueryRoute<M, Public>
where
    M: Queryable,
    M::Select: Serialize + Send + Sync + Unpin,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        let (route, _, _) = self.build_base();
        route.seal()
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for QueryRoute<M, ModelAuthorizer>
where
    M: Queryable,
    M::Select: Serialize + Send + Sync + Unpin,
    S: HasAuth + FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    S::Auth: QueryAuthorizer<S, M>,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        let (route, effective_graph, limits) = self.build_base();
        let meta_graph = effective_graph.clone();
        let auth_graph = effective_graph;

        route
            .with_meta(move |mut meta| {
                <S::Auth as QueryAuthorizer<S, M>>::update_meta(&mut meta, &meta_graph);
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                let auth_graph = auth_graph.clone();
                Arc::new(
                    move |mut w: WithCtx<Validated<Query<M>>, S>, req: Request| {
                        let auth_graph = auth_graph.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            let ctx = QueryAuthContext {
                                query: &mut w.ctx.0,
                                graph: &auth_graph,
                                limits: &limits,
                            };
                            if let Err(err) = w.inner.auth().authorize(&w.inner, ctx).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

impl<M, S, DbIdx, F, Fut> IntoRoute<S, DbIdx> for QueryRoute<M, FnAuthorizer<F>>
where
    M: Queryable,
    M::Select: Serialize + Send + Sync + Unpin,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    F: Fn(&S, &mut Query<M>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    fn into_route(self) -> Route<S, S> {
        let authorize = Arc::new(self.authorizer.0);
        let route = QueryRoute::<M, Public> {
            path: self.path,
            limits: self.limits,
            graph: self.graph,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: Public,
            _marker: PhantomData,
        };
        let (base, _, _) = route.build_base();

        base.with_after_validation(Middleware::from_fn(move |next| {
            let authorize = authorize.clone();
            Arc::new(
                move |mut w: WithCtx<Validated<Query<M>>, S>, req: Request| {
                    let authorize = authorize.clone();
                    let next = next.clone();
                    Box::pin(async move {
                        if let Err(err) = authorize(&w.inner, &mut w.ctx.0).await {
                            return err.into_response();
                        }
                        next(w, req).await
                    })
                },
            )
        }))
        .seal()
    }
}

/// Builder for a `POST` insert route on an `Insertable` model `M`.
pub struct InsertRoute<M, A = ModelAuthorizer> {
    path: String,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates an authorized `POST` insert route builder for `M`.
pub fn insert_route<M: Insertable>(path: impl Into<String>) -> InsertRoute<M, ModelAuthorizer> {
    InsertRoute {
        path: path.into(),
        batchable: true,
        operation_id: None,
        authorizer: ModelAuthorizer,
        _marker: PhantomData,
    }
}

/// Creates an unauthenticated `POST` insert route builder for `M`.
pub fn public_insert_route<M: Insertable>(path: impl Into<String>) -> InsertRoute<M, Public> {
    InsertRoute {
        path: path.into(),
        batchable: true,
        operation_id: None,
        authorizer: Public,
        _marker: PhantomData,
    }
}

impl<M, A> InsertRoute<M, A> {
    pub fn not_batchable(mut self) -> Self {
        self.batchable = false;
        self
    }

    pub fn operation_id(mut self, operation_id: impl Into<String>) -> Self {
        self.operation_id = Some(operation_id.into());
        self
    }

    /// Replaces the route's authorizer with a closure over the parsed insert inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> InsertRoute<M, FnAuthorizer<F>>
    where
        M: Insertable,
        F: Fn(&S, &[M::Insert]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        InsertRoute {
            path: self.path,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: FnAuthorizer(authorize),
            _marker: PhantomData,
        }
    }

    fn build_base<S, DbIdx>(self) -> Route<S, WithCtx<Validated<Vec<M::Insert>>, S>>
    where
        M: Insertable,
        M::Insert: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
        <M::Insert as InsertRow>::Key: Schema + Serialize,
        <M::Insert as Validate>::Context: Default,
        S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
        DbIdx: 'static,
    {
        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let entries = respond::parse_json_body::<Vec<M::Insert>>(&req.body)?;
            Ok(Validated(entries))
        });

        let handle: crate::http::Handler<WithCtx<Validated<Vec<M::Insert>>, S>> =
            Arc::new(move |w, _req| {
                Box::pin(async move {
                    let pool = FromState::<Db, DbIdx>::from_state(&w.inner);
                    match ops::insert::<M::Insert>(pool, w.ctx.0).await {
                        Ok(keys) => Response::json(StatusCode::CREATED, &keys),
                        Err(error) => error.into_response(),
                    }
                })
            });

        Route::new(Method::POST, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("insert{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta.body_schema = Some(SchemaExpr::array(<M::Insert as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::Insert as InsertRow>::Key as Schema>::schema(),
                ));
                meta
            })
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for InsertRoute<M, Public>
where
    M: Insertable,
    M::Insert: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Insert as InsertRow>::Key: Schema + Serialize,
    <M::Insert as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base().seal()
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for InsertRoute<M, ModelAuthorizer>
where
    M: Insertable,
    M::Insert: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Insert as InsertRow>::Key: Schema + Serialize,
    <M::Insert as Validate>::Context: Default,
    S: HasAuth + FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    S::Auth: InsertAuthorizer<S, M>,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base()
            .with_meta(move |mut meta| {
                <S::Auth as InsertAuthorizer<S, M>>::update_meta(&mut meta);
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Insert>>, S>, req: Request| {
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = w.inner.auth().authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

impl<M, S, DbIdx, F, Fut> IntoRoute<S, DbIdx> for InsertRoute<M, FnAuthorizer<F>>
where
    M: Insertable,
    M::Insert: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Insert as InsertRow>::Key: Schema + Serialize,
    <M::Insert as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    F: Fn(&S, &[M::Insert]) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    fn into_route(self) -> Route<S, S> {
        let authorize = Arc::new(self.authorizer.0);
        let route = InsertRoute::<M, Public> {
            path: self.path,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: Public,
            _marker: PhantomData,
        };

        route
            .build_base()
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorize = authorize.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Insert>>, S>, req: Request| {
                        let authorize = authorize.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

/// Builder for a `PATCH` route on a `Patchable` model `M`.
pub struct PatchRoute<M, A = ModelAuthorizer> {
    path: String,
    limits: PatchLimits,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates an authorized `PATCH` route builder for `M`.
pub fn patch_route<M: Patchable>(path: impl Into<String>) -> PatchRoute<M, ModelAuthorizer> {
    PatchRoute {
        path: path.into(),
        limits: PatchLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: ModelAuthorizer,
        _marker: PhantomData,
    }
}

/// Creates an unauthenticated `PATCH` route builder for `M`.
pub fn public_patch_route<M: Patchable>(path: impl Into<String>) -> PatchRoute<M, Public> {
    PatchRoute {
        path: path.into(),
        limits: PatchLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: Public,
        _marker: PhantomData,
    }
}

impl<M, A> PatchRoute<M, A> {
    pub fn max_batch_size(mut self, max_batch_size: usize) -> Self {
        self.limits.max_batch_size = max_batch_size;
        self
    }

    pub fn limits(mut self, limits: PatchLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn not_batchable(mut self) -> Self {
        self.batchable = false;
        self
    }

    pub fn operation_id(mut self, operation_id: impl Into<String>) -> Self {
        self.operation_id = Some(operation_id.into());
        self
    }

    /// Replaces the route's authorizer with a closure over the parsed patch inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> PatchRoute<M, FnAuthorizer<F>>
    where
        M: Patchable,
        F: Fn(&S, &[M::Patch]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        PatchRoute {
            path: self.path,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: FnAuthorizer(authorize),
            _marker: PhantomData,
        }
    }

    fn build_base<S, DbIdx>(self) -> Route<S, WithCtx<Validated<Vec<M::Patch>>, S>>
    where
        M: Patchable,
        M::Patch: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
        <M::Patch as PatchRow>::Result: Schema,
        <M::Patch as Validate>::Context: Default,
        S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
        DbIdx: 'static,
    {
        let limits = self.limits;

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let entries = respond::parse_json_body::<Vec<M::Patch>>(&req.body)?;
            for entry in &entries {
                entry.validate()?;
            }
            crate::db::check_patch_preconditions(&entries, limits)?;
            Ok(Validated(entries))
        });

        let handle: crate::http::Handler<WithCtx<Validated<Vec<M::Patch>>, S>> =
            Arc::new(move |w, _req| {
                Box::pin(async move {
                    let pool = FromState::<Db, DbIdx>::from_state(&w.inner);
                    match ops::patch_with_limits::<M::Patch>(pool, w.ctx.0, limits).await {
                        Ok(results) => Response::json(StatusCode::OK, &results),
                        Err(error) => error.into_response(),
                    }
                })
            });

        Route::new(Method::PATCH, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("patch{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta.body_schema = Some(SchemaExpr::array(<M::Patch as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::Patch as PatchRow>::Result as Schema>::schema(),
                ));
                meta
            })
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for PatchRoute<M, Public>
where
    M: Patchable,
    M::Patch: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Patch as PatchRow>::Result: Schema,
    <M::Patch as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base().seal()
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for PatchRoute<M, ModelAuthorizer>
where
    M: Patchable,
    M::Patch: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Patch as PatchRow>::Result: Schema,
    <M::Patch as Validate>::Context: Default,
    S: HasAuth + FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    S::Auth: PatchAuthorizer<S, M>,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base()
            .with_meta(move |mut meta| {
                <S::Auth as PatchAuthorizer<S, M>>::update_meta(&mut meta);
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Patch>>, S>, req: Request| {
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = w.inner.auth().authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

impl<M, S, DbIdx, F, Fut> IntoRoute<S, DbIdx> for PatchRoute<M, FnAuthorizer<F>>
where
    M: Patchable,
    M::Patch: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Patch as PatchRow>::Result: Schema,
    <M::Patch as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    F: Fn(&S, &[M::Patch]) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    fn into_route(self) -> Route<S, S> {
        let authorize = Arc::new(self.authorizer.0);
        let route = PatchRoute::<M, Public> {
            path: self.path,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: Public,
            _marker: PhantomData,
        };

        route
            .build_base()
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorize = authorize.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Patch>>, S>, req: Request| {
                        let authorize = authorize.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

/// Builder for a `PUT` merge route on a `Mergeable` model `M`.
pub struct MergeRoute<M, A = ModelAuthorizer> {
    path: String,
    limits: MergeLimits,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates an authorized `PUT` merge route builder for `M`.
pub fn merge_route<M: Mergeable>(path: impl Into<String>) -> MergeRoute<M, ModelAuthorizer> {
    MergeRoute {
        path: path.into(),
        limits: MergeLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: ModelAuthorizer,
        _marker: PhantomData,
    }
}

/// Creates an unauthenticated `PUT` merge route builder for `M`.
pub fn public_merge_route<M: Mergeable>(path: impl Into<String>) -> MergeRoute<M, Public> {
    MergeRoute {
        path: path.into(),
        limits: MergeLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: Public,
        _marker: PhantomData,
    }
}

impl<M, A> MergeRoute<M, A> {
    pub fn max_batch_size(mut self, max_batch_size: usize) -> Self {
        self.limits.max_batch_size = max_batch_size;
        self
    }

    pub fn limits(mut self, limits: MergeLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn not_batchable(mut self) -> Self {
        self.batchable = false;
        self
    }

    pub fn operation_id(mut self, operation_id: impl Into<String>) -> Self {
        self.operation_id = Some(operation_id.into());
        self
    }

    /// Replaces the route's authorizer with a closure over the parsed merge inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> MergeRoute<M, FnAuthorizer<F>>
    where
        M: Mergeable,
        F: Fn(&S, &[M::Merge]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        MergeRoute {
            path: self.path,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: FnAuthorizer(authorize),
            _marker: PhantomData,
        }
    }

    fn build_base<S, DbIdx>(self) -> Route<S, WithCtx<Validated<Vec<M::Merge>>, S>>
    where
        M: Mergeable,
        M::Merge: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
        <M::Merge as MergeRow>::Result: Schema,
        <M::Merge as Validate>::Context: Default,
        S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
        DbIdx: 'static,
    {
        let limits = self.limits;

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let entries = respond::parse_json_body::<Vec<M::Merge>>(&req.body)?;
            for entry in &entries {
                entry.validate()?;
            }
            crate::db::check_merge_preconditions(&entries, limits)?;
            Ok(Validated(entries))
        });

        let handle: crate::http::Handler<WithCtx<Validated<Vec<M::Merge>>, S>> =
            Arc::new(move |w, _req| {
                Box::pin(async move {
                    let pool = FromState::<Db, DbIdx>::from_state(&w.inner);
                    match ops::merge_with_limits::<M::Merge>(pool, w.ctx.0, limits).await {
                        Ok(outcomes) => Response::json(StatusCode::OK, &outcomes),
                        Err(error) => error.into_response(),
                    }
                })
            });

        Route::new(Method::PUT, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("merge{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta.body_schema = Some(SchemaExpr::array(<M::Merge as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(<crate::db::MergeOutcome<
                    <M::Merge as MergeRow>::Result,
                > as Schema>::schema(
                )));
                meta
            })
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for MergeRoute<M, Public>
where
    M: Mergeable,
    M::Merge: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Merge as MergeRow>::Result: Schema,
    <M::Merge as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base().seal()
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for MergeRoute<M, ModelAuthorizer>
where
    M: Mergeable,
    M::Merge: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Merge as MergeRow>::Result: Schema,
    <M::Merge as Validate>::Context: Default,
    S: HasAuth + FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    S::Auth: MergeAuthorizer<S, M>,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base()
            .with_meta(move |mut meta| {
                <S::Auth as MergeAuthorizer<S, M>>::update_meta(&mut meta);
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Merge>>, S>, req: Request| {
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = w.inner.auth().authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

impl<M, S, DbIdx, F, Fut> IntoRoute<S, DbIdx> for MergeRoute<M, FnAuthorizer<F>>
where
    M: Mergeable,
    M::Merge: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Merge as MergeRow>::Result: Schema,
    <M::Merge as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    F: Fn(&S, &[M::Merge]) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    fn into_route(self) -> Route<S, S> {
        let authorize = Arc::new(self.authorizer.0);
        let route = MergeRoute::<M, Public> {
            path: self.path,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: Public,
            _marker: PhantomData,
        };

        route
            .build_base()
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorize = authorize.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Merge>>, S>, req: Request| {
                        let authorize = authorize.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

/// Builder for a `DELETE` route on a `Deletable` model `M`.
pub struct DeleteRoute<M, A = ModelAuthorizer> {
    path: String,
    limits: DeleteLimits,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates an authorized `DELETE` route builder for `M`.
pub fn delete_route<M: Deletable>(path: impl Into<String>) -> DeleteRoute<M, ModelAuthorizer> {
    DeleteRoute {
        path: path.into(),
        limits: DeleteLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: ModelAuthorizer,
        _marker: PhantomData,
    }
}

/// Creates an unauthenticated `DELETE` route builder for `M`.
pub fn public_delete_route<M: Deletable>(path: impl Into<String>) -> DeleteRoute<M, Public> {
    DeleteRoute {
        path: path.into(),
        limits: DeleteLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: Public,
        _marker: PhantomData,
    }
}

impl<M, A> DeleteRoute<M, A> {
    pub fn max_batch_size(mut self, max_batch_size: usize) -> Self {
        self.limits.max_batch_size = max_batch_size;
        self
    }

    pub fn limits(mut self, limits: DeleteLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn not_batchable(mut self) -> Self {
        self.batchable = false;
        self
    }

    pub fn operation_id(mut self, operation_id: impl Into<String>) -> Self {
        self.operation_id = Some(operation_id.into());
        self
    }

    /// Replaces the route's authorizer with a closure over the parsed delete inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> DeleteRoute<M, FnAuthorizer<F>>
    where
        M: Deletable,
        F: Fn(&S, &[M::DeleteKey]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        DeleteRoute {
            path: self.path,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: FnAuthorizer(authorize),
            _marker: PhantomData,
        }
    }

    fn build_base<S, DbIdx>(self) -> Route<S, WithCtx<Validated<Vec<M::DeleteKey>>, S>>
    where
        M: Deletable,
        M::DeleteKey: Schema + DeserializeOwned + Serialize + Send + Sync + 'static,
        <M::DeleteKey as DeleteKey>::Key: Schema,
        S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
        DbIdx: 'static,
    {
        let limits = self.limits;

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let keys = respond::parse_json_body::<Vec<M::DeleteKey>>(&req.body)?;
            crate::db::check_delete_preconditions(&keys, limits)?;
            Ok(Validated(keys))
        });

        let handle: crate::http::Handler<WithCtx<Validated<Vec<M::DeleteKey>>, S>> =
            Arc::new(move |w, _req| {
                Box::pin(async move {
                    let pool = FromState::<Db, DbIdx>::from_state(&w.inner);
                    match ops::delete_with_limits::<M::DeleteKey>(pool, w.ctx.0, limits).await {
                        Ok(keys) => Response::json(StatusCode::OK, &keys),
                        Err(error) => error.into_response(),
                    }
                })
            });

        Route::new(Method::DELETE, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("delete{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta.body_schema = Some(SchemaExpr::array(<M::DeleteKey as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::DeleteKey as DeleteKey>::Key as Schema>::schema(),
                ));
                meta
            })
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for DeleteRoute<M, Public>
where
    M: Deletable,
    M::DeleteKey: Schema + DeserializeOwned + Serialize + Send + Sync + 'static,
    <M::DeleteKey as DeleteKey>::Key: Schema,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base().seal()
    }
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for DeleteRoute<M, ModelAuthorizer>
where
    M: Deletable,
    M::DeleteKey: Schema + DeserializeOwned + Serialize + Send + Sync + 'static,
    <M::DeleteKey as DeleteKey>::Key: Schema,
    S: HasAuth + FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    S::Auth: DeleteAuthorizer<S, M>,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.build_base()
            .with_meta(move |mut meta| {
                <S::Auth as DeleteAuthorizer<S, M>>::update_meta(&mut meta);
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::DeleteKey>>, S>, req: Request| {
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = w.inner.auth().authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}

impl<M, S, DbIdx, F, Fut> IntoRoute<S, DbIdx> for DeleteRoute<M, FnAuthorizer<F>>
where
    M: Deletable,
    M::DeleteKey: Schema + DeserializeOwned + Serialize + Send + Sync + 'static,
    <M::DeleteKey as DeleteKey>::Key: Schema,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    F: Fn(&S, &[M::DeleteKey]) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    fn into_route(self) -> Route<S, S> {
        let authorize = Arc::new(self.authorizer.0);
        let route = DeleteRoute::<M, Public> {
            path: self.path,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer: Public,
            _marker: PhantomData,
        };

        route
            .build_base()
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorize = authorize.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::DeleteKey>>, S>, req: Request| {
                        let authorize = authorize.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorize(&w.inner, &w.ctx.0).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }))
            .seal()
    }
}
