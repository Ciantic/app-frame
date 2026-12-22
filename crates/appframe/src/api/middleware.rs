//! Composable middlewares and route-level metadata.

use crate::api::ApiResult;
use crate::api::Handler;
use crate::api::Request;
use crate::api::StreamHandler;
use crate::state::WithCtx;
use std::future::Future;
use std::sync::Arc;

/// One variant of a typed error payload for SDK/OpenAPI metadata.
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

/// Delivery mode of a stream route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    ServerPush,
    Bidirectional,
}

/// Stream-specific metadata attached to `RouteMeta` for pure WebSocket stream routes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamSpec {
    pub kind: StreamKind,
    pub event_schema: crate::schema::SchemaExpr,
    pub client_message_schema: Option<crate::schema::SchemaExpr>,
}

/// Route-level metadata inspected or updated by middlewares and batching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteMeta {
    pub operation_id: Option<String>,
    pub batchable: bool,
    pub transactional: bool,
    pub database_slots: Vec<&'static str>,
    pub ws_rpc: bool,
    pub permissions: Vec<String>,
    pub scoped_permissions: Vec<String>,
    pub require_auth: bool,
    pub query_route: Option<crate::schema::QueryRouteSpec>,
    pub query_schema: Option<crate::schema::SchemaExpr>,
    pub body_schema: Option<crate::schema::SchemaExpr>,
    pub output_schema: Option<crate::schema::SchemaExpr>,
    pub stream: Option<StreamSpec>,
    pub extra_schemas: Vec<crate::schema::SchemaExpr>,
    pub errors: Vec<ErrorSpec>,
}

impl Default for RouteMeta {
    fn default() -> Self {
        Self {
            operation_id: None,
            batchable: true,
            transactional: false,
            database_slots: Vec::new(),
            ws_rpc: true,
            permissions: Vec::new(),
            scoped_permissions: Vec::new(),
            require_auth: false,
            query_route: None,
            query_schema: None,
            body_schema: None,
            output_schema: None,
            stream: None,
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

    pub fn add_scoped_permission(&mut self, perm: String) {
        if !self.scoped_permissions.contains(&perm) {
            self.scoped_permissions.push(perm);
        }
    }
}

type Transform<SOut, SIn> = Arc<dyn Fn(Handler<SIn>) -> Handler<SOut> + Send + Sync>;
type StreamTransform<SOut, SIn> =
    Arc<dyn Fn(StreamHandler<SIn>) -> StreamHandler<SOut> + Send + Sync>;
type MetaUpdater = Arc<dyn Fn(RouteMeta) -> RouteMeta + Send + Sync>;

/// A composable middleware adapting handlers and updating `RouteMeta`.
pub struct Middleware<SOut, SIn> {
    apply: Transform<SOut, SIn>,
    apply_stream: Option<StreamTransform<SOut, SIn>>,
    update_meta: MetaUpdater,
}

impl<SOut, SIn> Clone for Middleware<SOut, SIn> {
    fn clone(&self) -> Self {
        Self {
            apply: self.apply.clone(),
            apply_stream: self.apply_stream.clone(),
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
            apply_stream: None,
            update_meta: Arc::new(|meta| meta),
        }
    }

    pub fn from_fns<F, G>(apply: F, apply_stream: G) -> Self
    where
        F: Fn(Handler<SIn>) -> Handler<SOut> + Send + Sync + 'static,
        G: Fn(StreamHandler<SIn>) -> StreamHandler<SOut> + Send + Sync + 'static,
    {
        Self {
            apply: Arc::new(apply),
            apply_stream: Some(Arc::new(apply_stream)),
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

    pub fn apply_stream(&self, next: StreamHandler<SIn>) -> StreamHandler<SOut> {
        let apply_stream = self
            .apply_stream
            .as_ref()
            .expect("middleware does not support stream routes");
        apply_stream(next)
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
        let apply_stream = match (self.apply_stream, inner.apply_stream) {
            (Some(outer_stream), Some(inner_stream)) => {
                Some(Arc::new(move |next| outer_stream(inner_stream(next)))
                    as StreamTransform<SOut, SNext>)
            }
            _ => None,
        };
        let outer_meta = self.update_meta;
        let inner_meta = inner.update_meta;

        Middleware {
            apply: Arc::new(move |next| outer_apply(inner_apply(next))),
            apply_stream,
            update_meta: Arc::new(move |meta| outer_meta(inner_meta(meta))),
        }
    }
}

impl<S> Middleware<S, S>
where
    S: Send + Sync + 'static,
{
    pub fn identity() -> Self {
        Self::from_fns(|next| next, |next| next)
    }

    /// Lifts a short-circuiting pre-handler guard into a `Middleware<S, S>`.
    pub fn guard<F, Fut>(f: F) -> Self
    where
        F: Fn(&S, &Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        let f_rpc = Arc::new(f);
        let f_stream = f_rpc.clone();
        Self::from_fns(
            move |next| {
                let f = f_rpc.clone();
                Arc::new(move |state, req| {
                    let f = f.clone();
                    let next = next.clone();
                    Box::pin(async move {
                        f(&state, &req).await?;
                        next(state, req).await
                    })
                })
            },
            move |next| {
                let f = f_stream.clone();
                Arc::new(move |state, req, ctx| {
                    let f = f.clone();
                    let next = next.clone();
                    Box::pin(async move {
                        f(&state, &req).await?;
                        next(state, req, ctx).await
                    })
                })
            },
        )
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
        Fut: Future<Output = ApiResult<E>> + Send + 'static,
    {
        let f_rpc = Arc::new(f);
        let f_stream = f_rpc.clone();
        Self::from_fns(
            move |next| {
                let f = f_rpc.clone();
                Arc::new(move |state, req| {
                    let f = f.clone();
                    let next = next.clone();
                    Box::pin(async move {
                        let ctx = f(&state, &req).await?;
                        next(WithCtx::new(ctx, state), req).await
                    })
                })
            },
            move |next| {
                let f = f_stream.clone();
                Arc::new(move |state, req, stream_ctx| {
                    let f = f.clone();
                    let next = next.clone();
                    Box::pin(async move {
                        let ctx = f(&state, &req).await?;
                        next(WithCtx::new(ctx, state), req, stream_ctx).await
                    })
                })
            },
        )
    }

    /// Lifts a synchronous fallible extractor into a state-enriching `Middleware<S, WithCtx<E, S>>`.
    pub fn provide_sync<F>(f: F) -> Self
    where
        F: Fn(&S, &Request) -> ApiResult<E> + Send + Sync + 'static,
    {
        let f_rpc = Arc::new(f);
        let f_stream = f_rpc.clone();
        Self::from_fns(
            move |next| {
                let f = f_rpc.clone();
                Arc::new(move |state, req| {
                    let f = f.clone();
                    let next = next.clone();
                    Box::pin(async move {
                        let ctx = f(&state, &req)?;
                        next(WithCtx::new(ctx, state), req).await
                    })
                })
            },
            move |next| {
                let f = f_stream.clone();
                Arc::new(move |state, req, stream_ctx| {
                    let f = f.clone();
                    let next = next.clone();
                    Box::pin(async move {
                        let ctx = f(&state, &req)?;
                        next(WithCtx::new(ctx, state), req, stream_ctx).await
                    })
                })
            },
        )
    }
}
