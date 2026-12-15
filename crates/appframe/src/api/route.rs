//! Composable routes with an open splice point between validation middleware and handler.

use crate::api::ApiResult;
use crate::api::Handler;
use crate::api::Method;
use crate::api::Middleware;
use crate::api::Request;
use crate::api::RouteMeta;
use crate::api::StreamHandler;
use crate::state::WithCtx;
use std::future::Future;
use std::sync::Arc;

/// Wrapper around validated route input `I` stored in `WithCtx<Validated<I>, S>`.
#[derive(Debug, Clone)]
pub struct Validated<I>(pub I);

impl<I, S: crate::state::HasAuth> crate::state::HasAuth for WithCtx<Validated<I>, S> {
    type Auth = S::Auth;

    fn auth(&self) -> &Self::Auth {
        self.inner.auth()
    }
}

/// HTTP transport binding for a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpEndpoint {
    pub method: Method,
    pub path: String,
}

/// Handler kind for a route: either request/response RPC or a long-lived stream.
pub enum RouteKind<S> {
    RequestResponse(Handler<S>),
    Stream(StreamHandler<S>),
}

impl<S> Clone for RouteKind<S> {
    fn clone(&self) -> Self {
        match self {
            Self::RequestResponse(handler) => Self::RequestResponse(handler.clone()),
            Self::Stream(handler) => Self::Stream(handler.clone()),
        }
    }
}

/// A composable route with an open splice point between `middleware` and `kind`.
pub struct Route<SOut, SIn> {
    pub http: Option<HttpEndpoint>,
    pub middleware: Middleware<SOut, SIn>,
    pub kind: RouteKind<SIn>,
    pub metadata: RouteMeta,
}

impl<SOut, SIn> Clone for Route<SOut, SIn> {
    fn clone(&self) -> Self {
        Self {
            http: self.http.clone(),
            middleware: self.middleware.clone(),
            kind: self.kind.clone(),
            metadata: self.metadata.clone(),
        }
    }
}

impl<S> Route<S, S>
where
    S: Send + Sync + 'static,
{
    pub fn of_handler(handle: Handler<S>) -> Self {
        Self {
            http: None,
            middleware: Middleware::identity(),
            kind: RouteKind::RequestResponse(handle),
            metadata: RouteMeta::default(),
        }
    }

    pub fn of_http_handler(method: Method, path: impl Into<String>, handle: Handler<S>) -> Self {
        Self::of_handler(handle).with_http(method, path)
    }

    pub fn of_stream_handler(handle: StreamHandler<S>) -> Self {
        Self::stream(Middleware::identity(), handle)
    }
}

impl<SOut, SIn> Route<SOut, SIn>
where
    SOut: Send + Sync + 'static,
    SIn: Send + Sync + 'static,
{
    pub fn new(middleware: Middleware<SOut, SIn>, handle: Handler<SIn>) -> Self {
        Self {
            http: None,
            middleware,
            kind: RouteKind::RequestResponse(handle),
            metadata: RouteMeta::default(),
        }
    }

    pub fn stream(middleware: Middleware<SOut, SIn>, handle: StreamHandler<SIn>) -> Self {
        let mut metadata = RouteMeta::default();
        metadata.ws_rpc = false;
        Self {
            http: None,
            middleware,
            kind: RouteKind::Stream(handle),
            metadata,
        }
    }

    pub fn http(
        method: Method,
        path: impl Into<String>,
        middleware: Middleware<SOut, SIn>,
        handle: Handler<SIn>,
    ) -> Self {
        Self::new(middleware, handle).with_http(method, path)
    }

    pub fn with_http(mut self, method: Method, path: impl Into<String>) -> Self {
        self.http = Some(HttpEndpoint {
            method,
            path: path.into(),
        });
        self
    }

    pub fn with_meta(mut self, f: impl FnOnce(RouteMeta) -> RouteMeta) -> Self {
        self.metadata = f(self.metadata);
        self
    }

    pub fn with_operation_id(mut self, operation_id: impl Into<String>) -> Self {
        self.metadata.operation_id = Some(operation_id.into());
        self
    }

    pub fn with_batchable(mut self, batchable: bool) -> Self {
        self.metadata.batchable = batchable;
        self
    }

    pub fn with_transactional(mut self, transactional: bool) -> Self {
        self.metadata.transactional = transactional;
        self
    }

    pub fn with_ws_rpc(mut self, ws_rpc: bool) -> Self {
        self.metadata.ws_rpc = ws_rpc;
        self
    }

    /// Wraps this route with an outer `Middleware<SNew, SOut>` running before `self.middleware`.
    pub fn with_middleware<SNew>(self, mw: Middleware<SNew, SOut>) -> Route<SNew, SIn>
    where
        SNew: Send + Sync + 'static,
    {
        let metadata = mw.apply_meta(self.metadata);
        Route {
            http: self.http,
            middleware: mw.and_then(self.middleware),
            kind: self.kind,
            metadata,
        }
    }

    /// Wraps the inner handler with an inner `Middleware<SIn, SIn>` running after `self.middleware`.
    pub fn with_after_validation(mut self, mw: Middleware<SIn, SIn>) -> Self {
        self.kind = match self.kind {
            RouteKind::RequestResponse(handle) => RouteKind::RequestResponse(mw.apply(handle)),
            RouteKind::Stream(handle) => RouteKind::Stream(mw.apply_stream(handle)),
        };
        self.metadata = mw.apply_meta(self.metadata);
        self
    }

    pub fn is_stream(&self) -> bool {
        matches!(self.kind, RouteKind::Stream(_))
    }

    /// Compiles a request/response route into a type-erased `Handler<SOut>`.
    pub fn to_handler(&self) -> Handler<SOut> {
        self.try_to_handler()
            .expect("called to_handler on a stream route")
    }

    pub fn try_to_handler(&self) -> Option<Handler<SOut>> {
        match &self.kind {
            RouteKind::RequestResponse(handle) => Some(self.middleware.apply(handle.clone())),
            RouteKind::Stream(_) => None,
        }
    }

    pub fn to_stream_handler(&self) -> Option<StreamHandler<SOut>> {
        match &self.kind {
            RouteKind::Stream(handle) => Some(self.middleware.apply_stream(handle.clone())),
            RouteKind::RequestResponse(_) => None,
        }
    }

    /// Seals `middleware` into `kind` so the route has uniform state `SOut`.
    pub fn seal(self) -> Route<SOut, SOut> {
        let kind = match self.kind {
            RouteKind::RequestResponse(handle) => {
                RouteKind::RequestResponse(self.middleware.apply(handle))
            }
            RouteKind::Stream(handle) => RouteKind::Stream(self.middleware.apply_stream(handle)),
        };
        Route {
            http: self.http,
            middleware: Middleware::identity(),
            kind,
            metadata: self.metadata,
        }
    }
}

impl<SOut, S, I> Route<SOut, WithCtx<Validated<I>, S>>
where
    SOut: Send + Sync + 'static,
    S: Send + Sync + 'static,
    I: Send + Sync + 'static,
{
    /// Wraps `self.handle` with a short-circuiting post-validation guard receiving `(&S, &Request, &I)`.
    pub fn with_after_validation_guard<F, Fut>(self, guard: F) -> Self
    where
        F: Fn(&S, &Request, &I) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        let guard = Arc::new(guard);
        self.with_after_validation(Middleware::guard(
            move |w: &WithCtx<Validated<I>, S>, req| guard(&w.inner, req, &w.ctx.0),
        ))
    }
}

/// Converts a route or route builder into a sealed `Route<S, S>`.
pub trait IntoRoute<S, Marker = ()> {
    fn into_route(self) -> Route<S, S>;
}

impl<S, SIn> IntoRoute<S, ()> for Route<S, SIn>
where
    S: Send + Sync + 'static,
    SIn: Send + Sync + 'static,
{
    fn into_route(self) -> Route<S, S> {
        self.seal()
    }
}
