//! Composable middlewares and route-level metadata.

use crate::http::ApiError;
use crate::http::Handler;
use crate::http::Request;
use crate::http::Response;
use crate::state::WithCtx;
use std::future::Future;
use std::sync::Arc;

/// One variant of a typed HTTP error payload for SDK/OpenAPI metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorVariant {
    pub code: String,
    pub status: u16,
}

/// Typed error schema and variants attached to a route's metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorSpec {
    pub schema: crate::schema::SchemaExpr,
    pub variants: Vec<ErrorVariant>,
}

/// Route-level metadata inspected or updated by middlewares and batching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteMeta {
    pub operation_id: Option<String>,
    pub batchable: bool,
    pub transactional: bool,
    pub permissions: Vec<String>,
    pub tenant_permissions: Vec<String>,
    pub require_auth: bool,
    pub query_route: Option<crate::schema::QueryRouteSpec>,
    pub query_schema: Option<crate::schema::SchemaExpr>,
    pub body_schema: Option<crate::schema::SchemaExpr>,
    pub output_schema: Option<crate::schema::SchemaExpr>,
    pub extra_schemas: Vec<crate::schema::SchemaExpr>,
    pub errors: Vec<ErrorSpec>,
}

impl Default for RouteMeta {
    fn default() -> Self {
        Self {
            operation_id: None,
            batchable: true,
            transactional: false,
            permissions: Vec::new(),
            tenant_permissions: Vec::new(),
            require_auth: false,
            query_route: None,
            query_schema: None,
            body_schema: None,
            output_schema: None,
            extra_schemas: Vec::new(),
            errors: Vec::new(),
        }
    }
}

impl RouteMeta {
    pub fn add_permission(&mut self, perm: String) {
        if !self.permissions.contains(&perm) {
            self.permissions.push(perm);
        }
    }

    pub fn add_tenant_permission(&mut self, perm: String) {
        if !self.tenant_permissions.contains(&perm) {
            self.tenant_permissions.push(perm);
        }
    }
}

type Transform<SOut, SIn> = Arc<dyn Fn(Handler<SIn>) -> Handler<SOut> + Send + Sync>;
type MetaUpdater = Arc<dyn Fn(RouteMeta) -> RouteMeta + Send + Sync>;

/// A composable middleware adapting a `Handler<SIn>` into a `Handler<SOut>` and updating `RouteMeta`.
pub struct Middleware<SOut, SIn> {
    apply: Transform<SOut, SIn>,
    update_meta: MetaUpdater,
}

impl<SOut, SIn> Clone for Middleware<SOut, SIn> {
    fn clone(&self) -> Self {
        Self {
            apply: self.apply.clone(),
            update_meta: self.update_meta.clone(),
        }
    }
}

impl<SOut, SIn> Middleware<SOut, SIn>
where
    SOut: Send + Sync + 'static,
    SIn: Send + Sync + 'static,
{
    pub fn from_fn<F>(apply: F) -> Self
    where
        F: Fn(Handler<SIn>) -> Handler<SOut> + Send + Sync + 'static,
    {
        Self {
            apply: Arc::new(apply),
            update_meta: Arc::new(|meta| meta),
        }
    }

    pub fn with_meta<F>(mut self, f: F) -> Self
    where
        F: Fn(RouteMeta) -> RouteMeta + Send + Sync + 'static,
    {
        let prev = self.update_meta;
        self.update_meta = Arc::new(move |meta| f(prev(meta)));
        self
    }

    pub fn apply(&self, next: Handler<SIn>) -> Handler<SOut> {
        (self.apply)(next)
    }

    pub fn apply_meta(&self, meta: RouteMeta) -> RouteMeta {
        (self.update_meta)(meta)
    }

    /// Composes `self` (outer) followed by `inner`.
    pub fn and_then<SNext>(self, inner: Middleware<SIn, SNext>) -> Middleware<SOut, SNext>
    where
        SNext: Send + Sync + 'static,
    {
        let outer_apply = self.apply;
        let inner_apply = inner.apply;
        let outer_meta = self.update_meta;
        let inner_meta = inner.update_meta;

        Middleware {
            apply: Arc::new(move |next| outer_apply(inner_apply(next))),
            update_meta: Arc::new(move |meta| outer_meta(inner_meta(meta))),
        }
    }
}

impl<S> Middleware<S, S>
where
    S: Send + Sync + 'static,
{
    pub fn identity() -> Self {
        Self::from_fn(|next| next)
    }

    /// Lifts a short-circuiting pre-handler guard into a `Middleware<S, S>`.
    pub fn guard<F, Fut>(f: F) -> Self
    where
        F: Fn(&S, &Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<Response>> + Send + 'static,
    {
        let f = Arc::new(f);
        Self::from_fn(move |next| {
            let f = f.clone();
            Arc::new(move |state, req| {
                let f = f.clone();
                let next = next.clone();
                Box::pin(async move {
                    if let Some(res) = f(&state, &req).await {
                        return res;
                    }
                    next(state, req).await
                })
            })
        })
    }
}

impl<S, E> Middleware<S, WithCtx<E, S>>
where
    S: Send + Sync + 'static,
    E: Send + Sync + 'static,
{
    /// Lifts a fallible extractor into a state-enriching `Middleware<S, WithCtx<E, S>>`.
    pub fn provide_result<F, Fut>(f: F) -> Self
    where
        F: Fn(&S, &Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<E, ApiError>> + Send + 'static,
    {
        let f = Arc::new(f);
        Self::from_fn(move |next| {
            let f = f.clone();
            Arc::new(move |state, req| {
                let f = f.clone();
                let next = next.clone();
                Box::pin(async move {
                    match f(&state, &req).await {
                        Ok(ctx) => next(WithCtx::new(ctx, state), req).await,
                        Err(error) => error.into_response(),
                    }
                })
            })
        })
    }

    /// Lifts a synchronous fallible extractor into a state-enriching `Middleware<S, WithCtx<E, S>>`.
    pub fn provide_sync<F>(f: F) -> Self
    where
        F: Fn(&S, &Request) -> Result<E, ApiError> + Send + Sync + 'static,
    {
        let f = Arc::new(f);
        Self::from_fn(move |next| {
            let f = f.clone();
            Arc::new(move |state, req| {
                let f = f.clone();
                let next = next.clone();
                Box::pin(async move {
                    match f(&state, &req) {
                        Ok(ctx) => next(WithCtx::new(ctx, state), req).await,
                        Err(error) => error.into_response(),
                    }
                })
            })
        })
    }
}
