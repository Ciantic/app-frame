//! Generic CRUD route builders for `dbkit` models.

use crate::ApiResult;
use crate::FromState;
use crate::HasSession;
use crate::IntoRoute;
use crate::ListParams;
use crate::Middleware;
use crate::Route;
use crate::RouteMeta;
use crate::Session;
use crate::Validated;
use crate::WithCtx;
use crate::authorize_query;
use crate::authorize_rows;
use crate::http::BoxFuture;
use crate::http::Method;
use crate::http::Request;
use crate::http::Response;
use crate::http::StatusCode;
use crate::ops;
use crate::respond;
use dbkit::Db;
use dbkit::Deletable;
use dbkit::DeleteKey;
use dbkit::DeleteLimits;
use dbkit::InsertRow;
use dbkit::Insertable;
use dbkit::MergeLimits;
use dbkit::MergeRow;
use dbkit::Mergeable;
use dbkit::Model;
use dbkit::PatchLimits;
use dbkit::PatchRow;
use dbkit::Patchable;
use dbkit::Query;
use dbkit::QueryGraph;
use dbkit::QueryLimits;
use dbkit::QueryRouteSpec;
use dbkit::Queryable;
use dbkit::Schema;
use dbkit::SchemaExpr;
use dbkit::TenantRow;
use garde::Validate;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;

/// Default CRUD authorizer backed by `authorize_rows` and `authorize_query`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionAuthorizer;

/// Authorizer that permits every request and declares no route permission metadata.
#[derive(Debug, Clone, Copy, Default)]
pub struct AllowAll;

/// Custom authorizer wrapper built by `.authorize(...)` on a CRUD route builder.
#[derive(Debug, Clone, Copy)]
pub struct FnAuthorizer<F>(pub F);

/// Inputs passed to `QueryAuthorizer::authorize` before query execution.
pub struct QueryAuthContext<'a, M: Queryable> {
    pub query: &'a mut Query<M>,
    pub graph: &'a QueryGraph,
    pub tenant_column: Option<&'static str>,
    pub scope: &'static str,
    pub action: &'static str,
}

/// Authorization hook receiving the parsed request input for insert, patch, merge and delete routes.
pub trait RowAuthorizer<S, R>: Send + Sync + 'static {
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        entries: &'a [R],
        scope: &'static str,
        action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>>;

    fn update_meta(
        &self,
        _meta: &mut RouteMeta,
        _has_tenant: bool,
        _scope: &'static str,
        _action: &'static str,
    ) {
    }
}

/// Authorization hook receiving the parsed `Query<M>` for a query route.
pub trait QueryAuthorizer<S, M: Queryable>: Send + Sync + 'static {
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        ctx: QueryAuthContext<'a, M>,
    ) -> BoxFuture<'a, ApiResult<()>>;

    fn update_meta(
        &self,
        _meta: &mut RouteMeta,
        _tenant_column: Option<&'static str>,
        _scope: &'static str,
        _action: &'static str,
    ) {
    }
}

impl<S, R> RowAuthorizer<S, R> for SessionAuthorizer
where
    S: HasSession,
    <S::Session as Session>::TenantId: DeserializeOwned,
    R: TenantRow,
{
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        entries: &'a [R],
        scope: &'static str,
        action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        let result = authorize_rows(state.session(), entries, scope, action);
        Box::pin(async move { result })
    }

    fn update_meta(
        &self,
        meta: &mut RouteMeta,
        has_tenant: bool,
        scope: &'static str,
        action: &'static str,
    ) {
        let perm = format!("{scope}:{action}");
        if has_tenant {
            meta.add_tenant_permission(perm);
        } else {
            meta.add_permission(perm);
        }
    }
}

impl<S, M> QueryAuthorizer<S, M> for SessionAuthorizer
where
    M: Queryable,
    S: HasSession,
    <S::Session as Session>::TenantId: Clone + DeserializeOwned,
{
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        ctx: QueryAuthContext<'a, M>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        let result = authorize_query(
            state.session(),
            ctx.query,
            ctx.graph,
            ctx.tenant_column,
            ctx.scope,
            ctx.action,
        );
        Box::pin(async move { result })
    }

    fn update_meta(
        &self,
        meta: &mut RouteMeta,
        tenant_column: Option<&'static str>,
        scope: &'static str,
        action: &'static str,
    ) {
        // A model-level override decides authorization, so declare it rather than the builder's default scope.
        if M::meta().query_permissions().is_empty() {
            let perm = format!("{scope}:{action}");
            if tenant_column.is_some() {
                meta.add_tenant_permission(perm);
            } else {
                meta.add_permission(perm);
            }
        } else {
            for perm in M::meta().query_permissions() {
                if tenant_column.is_some() {
                    meta.add_tenant_permission((*perm).to_owned());
                } else {
                    meta.add_permission((*perm).to_owned());
                }
            }
        }
    }
}

impl<S, R> RowAuthorizer<S, R> for AllowAll {
    fn authorize<'a>(
        &'a self,
        _state: &'a S,
        _entries: &'a [R],
        _scope: &'static str,
        _action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl<S, M: Queryable> QueryAuthorizer<S, M> for AllowAll {
    fn authorize<'a>(
        &'a self,
        _state: &'a S,
        _ctx: QueryAuthContext<'a, M>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl<S, R, F, Fut> RowAuthorizer<S, R> for FnAuthorizer<F>
where
    F: Fn(&S, &[R]) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        entries: &'a [R],
        _scope: &'static str,
        _action: &'static str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin((self.0)(state, entries))
    }
}

impl<S, M, F, Fut> QueryAuthorizer<S, M> for FnAuthorizer<F>
where
    M: Queryable,
    F: Fn(&S, &mut Query<M>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    fn authorize<'a>(
        &'a self,
        state: &'a S,
        ctx: QueryAuthContext<'a, M>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin((self.0)(state, ctx.query))
    }
}

/// Factory for building CRUD routes that share a common authorizer `A`.
#[derive(Debug, Clone, Copy)]
pub struct Crud<A> {
    authorizer: A,
}

impl<A: Clone> Crud<A> {
    pub fn new(authorizer: A) -> Self {
        Self { authorizer }
    }

    pub fn query<M: Queryable>(&self, path: impl Into<String>) -> QueryRoute<M, A> {
        query_route::<M>(path).authorizer(self.authorizer.clone())
    }

    pub fn insert<M: Insertable>(&self, path: impl Into<String>) -> InsertRoute<M, A> {
        insert_route::<M>(path).authorizer(self.authorizer.clone())
    }

    pub fn patch<M: Patchable>(&self, path: impl Into<String>) -> PatchRoute<M, A> {
        patch_route::<M>(path).authorizer(self.authorizer.clone())
    }

    pub fn merge<M: Mergeable>(&self, path: impl Into<String>) -> MergeRoute<M, A> {
        merge_route::<M>(path).authorizer(self.authorizer.clone())
    }

    pub fn delete<M: Deletable>(&self, path: impl Into<String>) -> DeleteRoute<M, A> {
        delete_route::<M>(path).authorizer(self.authorizer.clone())
    }
}

fn default_scope<M: Model>() -> &'static str {
    M::meta()
        .table()
        .map(|table| table.table)
        .unwrap_or("resource")
}

/// Builder for a `GET` query route on a `Queryable` model `M`.
pub struct QueryRoute<M, A = SessionAuthorizer> {
    path: String,
    scope: &'static str,
    action: &'static str,
    tenant_column: Option<&'static str>,
    limits: QueryLimits,
    graph: Option<QueryGraph>,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates a `GET` query route builder for `M` with defaults from `M::meta()`.
pub fn query_route<M: Queryable>(path: impl Into<String>) -> QueryRoute<M> {
    QueryRoute {
        path: path.into(),
        scope: default_scope::<M>(),
        action: "read",
        tenant_column: M::meta().tenant(),
        limits: QueryLimits {
            default_limit: ops::DEFAULT_LIMIT,
            ..QueryLimits::default()
        },
        graph: None,
        batchable: true,
        operation_id: None,
        authorizer: SessionAuthorizer,
        _marker: PhantomData,
    }
}

impl<M, A> QueryRoute<M, A> {
    pub fn permission(mut self, scope: &'static str, action: &'static str) -> Self {
        self.scope = scope;
        self.action = action;
        self
    }

    pub fn tenant_column(mut self, column: Option<&'static str>) -> Self {
        self.tenant_column = column;
        self
    }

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

    /// Replaces the route's authorizer with `authorizer`.
    pub fn authorizer<B>(self, authorizer: B) -> QueryRoute<M, B> {
        QueryRoute {
            path: self.path,
            scope: self.scope,
            action: self.action,
            tenant_column: self.tenant_column,
            limits: self.limits,
            graph: self.graph,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer,
            _marker: PhantomData,
        }
    }

    /// Replaces the route's authorizer with a closure over the parsed query input.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> QueryRoute<M, FnAuthorizer<F>>
    where
        M: Queryable,
        F: Fn(&S, &mut Query<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        self.authorizer(FnAuthorizer(authorize))
    }
}

impl<M, S, DbIdx, A> IntoRoute<S, DbIdx> for QueryRoute<M, A>
where
    M: Queryable,
    M::Select: Serialize + Send + Sync + Unpin,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    A: QueryAuthorizer<S, M>,
{
    fn into_route(self) -> Route<S, S> {
        let limits = self.limits;
        let scope = self.scope;
        let action = self.action;
        let tenant_column = self.tenant_column;
        let authorizer = Arc::new(self.authorizer);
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

        let meta_authorizer = authorizer.clone();
        let auth_graph = effective_graph;
        let route = Route::new(Method::GET, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("query{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta_authorizer.update_meta(&mut meta, tenant_column, scope, action);
                meta.extra_schemas.extend(spec.all_schema_exprs());
                meta.query_route = Some(spec);
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorizer = authorizer.clone();
                let auth_graph = auth_graph.clone();
                Arc::new(
                    move |mut w: WithCtx<Validated<Query<M>>, S>, req: Request| {
                        let authorizer = authorizer.clone();
                        let auth_graph = auth_graph.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            let ctx = QueryAuthContext {
                                query: &mut w.ctx.0,
                                graph: &auth_graph,
                                tenant_column,
                                scope,
                                action,
                            };
                            if let Err(err) = authorizer.authorize(&w.inner, ctx).await {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }));

        route.seal()
    }
}

/// Builder for a `POST` insert route on an `Insertable` model `M`.
pub struct InsertRoute<M, A = SessionAuthorizer> {
    path: String,
    scope: &'static str,
    action: &'static str,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates a `POST` insert route builder for `M`.
pub fn insert_route<M: Insertable>(path: impl Into<String>) -> InsertRoute<M> {
    InsertRoute {
        path: path.into(),
        scope: default_scope::<M>(),
        action: "create",
        batchable: true,
        operation_id: None,
        authorizer: SessionAuthorizer,
        _marker: PhantomData,
    }
}

impl<M, A> InsertRoute<M, A> {
    pub fn permission(mut self, scope: &'static str, action: &'static str) -> Self {
        self.scope = scope;
        self.action = action;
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

    /// Replaces the route's authorizer with `authorizer`.
    pub fn authorizer<B>(self, authorizer: B) -> InsertRoute<M, B> {
        InsertRoute {
            path: self.path,
            scope: self.scope,
            action: self.action,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer,
            _marker: PhantomData,
        }
    }

    /// Replaces the route's authorizer with a closure over the parsed insert inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> InsertRoute<M, FnAuthorizer<F>>
    where
        M: Insertable,
        F: Fn(&S, &[M::Insert]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        self.authorizer(FnAuthorizer(authorize))
    }
}

impl<M, S, DbIdx, A> IntoRoute<S, DbIdx> for InsertRoute<M, A>
where
    M: Insertable,
    M::Insert: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Insert as InsertRow>::Key: Schema + Serialize,
    <M::Insert as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    A: RowAuthorizer<S, M::Insert>,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let authorizer = Arc::new(self.authorizer);
        let has_tenant = M::meta().tenant().is_some();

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

        let meta_authorizer = authorizer.clone();
        let route = Route::new(Method::POST, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("insert{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta_authorizer.update_meta(&mut meta, has_tenant, scope, action);
                meta.body_schema = Some(SchemaExpr::array(<M::Insert as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::Insert as InsertRow>::Key as Schema>::schema(),
                ));
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorizer = authorizer.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Insert>>, S>, req: Request| {
                        let authorizer = authorizer.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorizer
                                .authorize(&w.inner, &w.ctx.0, scope, action)
                                .await
                            {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }));

        route.seal()
    }
}

/// Builder for a `PATCH` route on a `Patchable` model `M`.
pub struct PatchRoute<M, A = SessionAuthorizer> {
    path: String,
    scope: &'static str,
    action: &'static str,
    limits: PatchLimits,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates a `PATCH` route builder for `M`.
pub fn patch_route<M: Patchable>(path: impl Into<String>) -> PatchRoute<M> {
    PatchRoute {
        path: path.into(),
        scope: default_scope::<M>(),
        action: "patch",
        limits: PatchLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: SessionAuthorizer,
        _marker: PhantomData,
    }
}

impl<M, A> PatchRoute<M, A> {
    pub fn permission(mut self, scope: &'static str, action: &'static str) -> Self {
        self.scope = scope;
        self.action = action;
        self
    }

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

    /// Replaces the route's authorizer with `authorizer`.
    pub fn authorizer<B>(self, authorizer: B) -> PatchRoute<M, B> {
        PatchRoute {
            path: self.path,
            scope: self.scope,
            action: self.action,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer,
            _marker: PhantomData,
        }
    }

    /// Replaces the route's authorizer with a closure over the parsed patch inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> PatchRoute<M, FnAuthorizer<F>>
    where
        M: Patchable,
        F: Fn(&S, &[M::Patch]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        self.authorizer(FnAuthorizer(authorize))
    }
}

impl<M, S, DbIdx, A> IntoRoute<S, DbIdx> for PatchRoute<M, A>
where
    M: Patchable,
    M::Patch: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Patch as PatchRow>::Result: Schema,
    <M::Patch as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    A: RowAuthorizer<S, M::Patch>,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let limits = self.limits;
        let authorizer = Arc::new(self.authorizer);
        let has_tenant = M::meta().tenant().is_some();

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let entries = respond::parse_json_body::<Vec<M::Patch>>(&req.body)?;
            for entry in &entries {
                entry.validate()?;
            }
            dbkit::check_patch_preconditions(&entries, limits)?;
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

        let meta_authorizer = authorizer.clone();
        let route = Route::new(Method::PATCH, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("patch{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta_authorizer.update_meta(&mut meta, has_tenant, scope, action);
                meta.body_schema = Some(SchemaExpr::array(<M::Patch as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::Patch as PatchRow>::Result as Schema>::schema(),
                ));
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorizer = authorizer.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Patch>>, S>, req: Request| {
                        let authorizer = authorizer.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorizer
                                .authorize(&w.inner, &w.ctx.0, scope, action)
                                .await
                            {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }));

        route.seal()
    }
}

/// Builder for a `PUT` merge route on a `Mergeable` model `M`.
pub struct MergeRoute<M, A = SessionAuthorizer> {
    path: String,
    scope: &'static str,
    action: &'static str,
    limits: MergeLimits,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates a `PUT` merge route builder for `M`.
pub fn merge_route<M: Mergeable>(path: impl Into<String>) -> MergeRoute<M> {
    MergeRoute {
        path: path.into(),
        scope: default_scope::<M>(),
        action: "merge",
        limits: MergeLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: SessionAuthorizer,
        _marker: PhantomData,
    }
}

impl<M, A> MergeRoute<M, A> {
    pub fn permission(mut self, scope: &'static str, action: &'static str) -> Self {
        self.scope = scope;
        self.action = action;
        self
    }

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

    /// Replaces the route's authorizer with `authorizer`.
    pub fn authorizer<B>(self, authorizer: B) -> MergeRoute<M, B> {
        MergeRoute {
            path: self.path,
            scope: self.scope,
            action: self.action,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer,
            _marker: PhantomData,
        }
    }

    /// Replaces the route's authorizer with a closure over the parsed merge inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> MergeRoute<M, FnAuthorizer<F>>
    where
        M: Mergeable,
        F: Fn(&S, &[M::Merge]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        self.authorizer(FnAuthorizer(authorize))
    }
}

impl<M, S, DbIdx, A> IntoRoute<S, DbIdx> for MergeRoute<M, A>
where
    M: Mergeable,
    M::Merge: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Merge as MergeRow>::Result: Schema,
    <M::Merge as Validate>::Context: Default,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    A: RowAuthorizer<S, M::Merge>,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let limits = self.limits;
        let authorizer = Arc::new(self.authorizer);
        let has_tenant = M::meta().tenant().is_some();

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let entries = respond::parse_json_body::<Vec<M::Merge>>(&req.body)?;
            for entry in &entries {
                entry.validate()?;
            }
            dbkit::check_merge_preconditions(&entries, limits)?;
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

        let meta_authorizer = authorizer.clone();
        let route = Route::new(Method::PUT, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("merge{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta_authorizer.update_meta(&mut meta, has_tenant, scope, action);
                meta.body_schema = Some(SchemaExpr::array(<M::Merge as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(<dbkit::MergeOutcome<
                    <M::Merge as MergeRow>::Result,
                > as Schema>::schema(
                )));
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorizer = authorizer.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::Merge>>, S>, req: Request| {
                        let authorizer = authorizer.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorizer
                                .authorize(&w.inner, &w.ctx.0, scope, action)
                                .await
                            {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }));

        route.seal()
    }
}

/// Builder for a `DELETE` route on a `Deletable` model `M`.
pub struct DeleteRoute<M, A = SessionAuthorizer> {
    path: String,
    scope: &'static str,
    action: &'static str,
    limits: DeleteLimits,
    batchable: bool,
    operation_id: Option<String>,
    authorizer: A,
    _marker: PhantomData<fn() -> M>,
}

/// Creates a `DELETE` route builder for `M`.
pub fn delete_route<M: Deletable>(path: impl Into<String>) -> DeleteRoute<M> {
    DeleteRoute {
        path: path.into(),
        scope: default_scope::<M>(),
        action: "delete",
        limits: DeleteLimits::default(),
        batchable: true,
        operation_id: None,
        authorizer: SessionAuthorizer,
        _marker: PhantomData,
    }
}

impl<M, A> DeleteRoute<M, A> {
    pub fn permission(mut self, scope: &'static str, action: &'static str) -> Self {
        self.scope = scope;
        self.action = action;
        self
    }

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

    /// Replaces the route's authorizer with `authorizer`.
    pub fn authorizer<B>(self, authorizer: B) -> DeleteRoute<M, B> {
        DeleteRoute {
            path: self.path,
            scope: self.scope,
            action: self.action,
            limits: self.limits,
            batchable: self.batchable,
            operation_id: self.operation_id,
            authorizer,
            _marker: PhantomData,
        }
    }

    /// Replaces the route's authorizer with a closure over the parsed delete inputs.
    pub fn authorize<S, F, Fut>(self, authorize: F) -> DeleteRoute<M, FnAuthorizer<F>>
    where
        M: Deletable,
        F: Fn(&S, &[M::DeleteKey]) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        self.authorizer(FnAuthorizer(authorize))
    }
}

impl<M, S, DbIdx, A> IntoRoute<S, DbIdx> for DeleteRoute<M, A>
where
    M: Deletable,
    M::DeleteKey: Schema + DeserializeOwned + Serialize + Send + Sync + 'static,
    <M::DeleteKey as DeleteKey>::Key: Schema,
    S: FromState<Db, DbIdx> + Clone + Send + Sync + 'static,
    DbIdx: 'static,
    A: RowAuthorizer<S, M::DeleteKey>,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let limits = self.limits;
        let authorizer = Arc::new(self.authorizer);
        let has_tenant = M::meta().tenant().is_some();

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let keys = respond::parse_json_body::<Vec<M::DeleteKey>>(&req.body)?;
            dbkit::check_delete_preconditions(&keys, limits)?;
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

        let meta_authorizer = authorizer.clone();
        let route = Route::new(Method::DELETE, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("delete{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                meta_authorizer.update_meta(&mut meta, has_tenant, scope, action);
                meta.body_schema = Some(SchemaExpr::array(<M::DeleteKey as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::DeleteKey as DeleteKey>::Key as Schema>::schema(),
                ));
                meta
            })
            .with_after_validation(Middleware::from_fn(move |next| {
                let authorizer = authorizer.clone();
                Arc::new(
                    move |w: WithCtx<Validated<Vec<M::DeleteKey>>, S>, req: Request| {
                        let authorizer = authorizer.clone();
                        let next = next.clone();
                        Box::pin(async move {
                            if let Err(err) = authorizer
                                .authorize(&w.inner, &w.ctx.0, scope, action)
                                .await
                            {
                                return err.into_response();
                            }
                            next(w, req).await
                        })
                    },
                )
            }));

        route.seal()
    }
}
