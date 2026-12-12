//! Generic CRUD route builders for `dbkit` models.

use crate::ApiError;
use crate::FromState;
use crate::HasSession;
use crate::IntoRoute;
use crate::ListParams;
use crate::Middleware;
use crate::Route;
use crate::Session;
use crate::Validated;
use crate::WithCtx;
use crate::authorize_query;
use crate::authorize_rows;
use crate::http::Method;
use crate::http::Request;
use crate::http::Response;
use crate::http::StatusCode;
use crate::ops;
use crate::respond;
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
use dbkit::Selectable;
use garde::Validate;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::PgPool;
use std::marker::PhantomData;
use std::sync::Arc;

fn default_scope<M: Model>() -> &'static str {
    M::meta()
        .table()
        .map(|table| table.table)
        .unwrap_or("resource")
}

/// Builder for a `GET` query route on a `Queryable` model `M`.
pub struct QueryRoute<M> {
    path: String,
    scope: &'static str,
    action: &'static str,
    tenant_column: Option<&'static str>,
    limits: QueryLimits,
    graph: Option<QueryGraph>,
    batchable: bool,
    operation_id: Option<String>,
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
        _marker: PhantomData,
    }
}

impl<M> QueryRoute<M> {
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
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for QueryRoute<M>
where
    M: Queryable + Selectable,
    M::Select: Serialize + Send + Sync + Unpin,
    S: HasSession + FromState<PgPool, DbIdx> + Clone + Send + Sync + 'static,
    <S::Session as Session>::TenantId: Clone + DeserializeOwned,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        let limits = self.limits;
        let scope = self.scope;
        let action = self.action;
        let tenant_column = self.tenant_column;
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
                    let pool = FromState::<PgPool, DbIdx>::from_state(&w.inner);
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
                meta.extra_schemas.extend(spec.all_schema_exprs());
                meta.query_route = Some(spec);
                meta
            })
            .with_after_validation_guard(move |state, _req, query| {
                let result = authorize_query(
                    state.session(),
                    query,
                    &effective_graph,
                    tenant_column,
                    scope,
                    action,
                );
                async move { result.err().map(ApiError::into_response) }
            });

        route.seal()
    }
}

/// Builder for a `POST` insert route on an `Insertable` model `M`.
pub struct InsertRoute<M> {
    path: String,
    scope: &'static str,
    action: &'static str,
    batchable: bool,
    operation_id: Option<String>,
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
        _marker: PhantomData,
    }
}

impl<M> InsertRoute<M> {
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
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for InsertRoute<M>
where
    M: Insertable,
    M::Insert: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Insert as InsertRow>::Key: Schema + Serialize,
    <M::Insert as Validate>::Context: Default,
    S: HasSession + FromState<PgPool, DbIdx> + Clone + Send + Sync + 'static,
    <S::Session as Session>::TenantId: DeserializeOwned,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let has_tenant = M::meta().tenant().is_some();

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let entries = respond::parse_json_body::<Vec<M::Insert>>(&req.body)?;
            Ok(Validated(entries))
        });

        let handle: crate::http::Handler<WithCtx<Validated<Vec<M::Insert>>, S>> =
            Arc::new(move |w, _req| {
                Box::pin(async move {
                    let pool = FromState::<PgPool, DbIdx>::from_state(&w.inner);
                    match ops::insert::<M::Insert>(pool, w.ctx.0).await {
                        Ok(keys) => Response::json(StatusCode::CREATED, &keys),
                        Err(error) => error.into_response(),
                    }
                })
            });

        let route = Route::new(Method::POST, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("insert{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                let perm = format!("{scope}:{action}");
                if has_tenant {
                    meta.add_tenant_permission(perm);
                } else {
                    meta.add_permission(perm);
                }
                meta.body_schema = Some(SchemaExpr::array(<M::Insert as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::Insert as InsertRow>::Key as Schema>::schema(),
                ));
                meta
            })
            .with_after_validation_guard(move |state, _req, entries| {
                let result = authorize_rows(state.session(), entries, scope, action);
                async move { result.err().map(ApiError::into_response) }
            });

        route.seal()
    }
}

/// Builder for a `PATCH` route on a `Patchable` model `M`.
pub struct PatchRoute<M> {
    path: String,
    scope: &'static str,
    action: &'static str,
    limits: PatchLimits,
    batchable: bool,
    operation_id: Option<String>,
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
        _marker: PhantomData,
    }
}

impl<M> PatchRoute<M> {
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
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for PatchRoute<M>
where
    M: Patchable,
    M::Patch: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Patch as PatchRow>::Result: Schema,
    <M::Patch as Validate>::Context: Default,
    S: HasSession + FromState<PgPool, DbIdx> + Clone + Send + Sync + 'static,
    <S::Session as Session>::TenantId: DeserializeOwned,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let limits = self.limits;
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
                    let pool = FromState::<PgPool, DbIdx>::from_state(&w.inner);
                    match ops::patch_with_limits::<M::Patch>(pool, w.ctx.0, limits).await {
                        Ok(results) => Response::json(StatusCode::OK, &results),
                        Err(error) => error.into_response(),
                    }
                })
            });

        let route = Route::new(Method::PATCH, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("patch{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                let perm = format!("{scope}:{action}");
                if has_tenant {
                    meta.add_tenant_permission(perm);
                } else {
                    meta.add_permission(perm);
                }
                meta.body_schema = Some(SchemaExpr::array(<M::Patch as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::Patch as PatchRow>::Result as Schema>::schema(),
                ));
                meta
            })
            .with_after_validation_guard(move |state, _req, entries| {
                let result = authorize_rows(state.session(), entries, scope, action);
                async move { result.err().map(ApiError::into_response) }
            });

        route.seal()
    }
}

/// Builder for a `PUT` merge route on a `Mergeable` model `M`.
pub struct MergeRoute<M> {
    path: String,
    scope: &'static str,
    action: &'static str,
    limits: MergeLimits,
    batchable: bool,
    operation_id: Option<String>,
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
        _marker: PhantomData,
    }
}

impl<M> MergeRoute<M> {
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
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for MergeRoute<M>
where
    M: Mergeable,
    M::Merge: Schema + DeserializeOwned + Validate + Send + Sync + 'static,
    <M::Merge as MergeRow>::Result: Schema,
    <M::Merge as Validate>::Context: Default,
    S: HasSession + FromState<PgPool, DbIdx> + Clone + Send + Sync + 'static,
    <S::Session as Session>::TenantId: DeserializeOwned,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let limits = self.limits;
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
                    let pool = FromState::<PgPool, DbIdx>::from_state(&w.inner);
                    match ops::merge_with_limits::<M::Merge>(pool, w.ctx.0, limits).await {
                        Ok(outcomes) => Response::json(StatusCode::OK, &outcomes),
                        Err(error) => error.into_response(),
                    }
                })
            });

        let route = Route::new(Method::PUT, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("merge{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                let perm = format!("{scope}:{action}");
                if has_tenant {
                    meta.add_tenant_permission(perm);
                } else {
                    meta.add_permission(perm);
                }
                meta.body_schema = Some(SchemaExpr::array(<M::Merge as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(<dbkit::MergeOutcome<
                    <M::Merge as MergeRow>::Result,
                > as Schema>::schema(
                )));
                meta
            })
            .with_after_validation_guard(move |state, _req, entries| {
                let result = authorize_rows(state.session(), entries, scope, action);
                async move { result.err().map(ApiError::into_response) }
            });

        route.seal()
    }
}

/// Builder for a `DELETE` route on a `Deletable` model `M`.
pub struct DeleteRoute<M> {
    path: String,
    scope: &'static str,
    action: &'static str,
    limits: DeleteLimits,
    batchable: bool,
    operation_id: Option<String>,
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
        _marker: PhantomData,
    }
}

impl<M> DeleteRoute<M> {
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
}

impl<M, S, DbIdx> IntoRoute<S, DbIdx> for DeleteRoute<M>
where
    M: Deletable,
    M::DeleteKey: Schema + DeserializeOwned + Serialize + Send + Sync + 'static,
    <M::DeleteKey as DeleteKey>::Key: Schema,
    S: HasSession + FromState<PgPool, DbIdx> + Clone + Send + Sync + 'static,
    <S::Session as Session>::TenantId: DeserializeOwned,
    DbIdx: 'static,
{
    fn into_route(self) -> Route<S, S> {
        let scope = self.scope;
        let action = self.action;
        let limits = self.limits;
        let has_tenant = M::meta().tenant().is_some();

        let middleware = Middleware::provide_sync(move |_state: &S, req: &Request| {
            let keys = respond::parse_json_body::<Vec<M::DeleteKey>>(&req.body)?;
            dbkit::check_delete_preconditions(&keys, limits)?;
            Ok(Validated(keys))
        });

        let handle: crate::http::Handler<WithCtx<Validated<Vec<M::DeleteKey>>, S>> =
            Arc::new(move |w, _req| {
                Box::pin(async move {
                    let pool = FromState::<PgPool, DbIdx>::from_state(&w.inner);
                    match ops::delete_with_limits::<M::DeleteKey>(pool, w.ctx.0, limits).await {
                        Ok(keys) => Response::json(StatusCode::OK, &keys),
                        Err(error) => error.into_response(),
                    }
                })
            });

        let route = Route::new(Method::DELETE, self.path, middleware, handle)
            .with_batchable(self.batchable)
            .with_transactional(true)
            .with_operation_id(
                self.operation_id
                    .unwrap_or_else(|| format!("delete{}", M::ENTITY_NAME)),
            )
            .with_meta(move |mut meta| {
                let perm = format!("{scope}:{action}");
                if has_tenant {
                    meta.add_tenant_permission(perm);
                } else {
                    meta.add_permission(perm);
                }
                meta.body_schema = Some(SchemaExpr::array(<M::DeleteKey as Schema>::schema()));
                meta.output_schema = Some(SchemaExpr::array(
                    <<M::DeleteKey as DeleteKey>::Key as Schema>::schema(),
                ));
                meta
            })
            .with_after_validation_guard(move |state, _req, keys| {
                let result = authorize_rows(state.session(), keys, scope, action);
                async move { result.err().map(ApiError::into_response) }
            });

        route.seal()
    }
}
