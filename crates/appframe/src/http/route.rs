//! Composable routes with an open splice point between validation middleware and handler.

use crate::http::Handler;
use crate::http::Method;
use crate::http::Middleware;
use crate::http::Request;
use crate::http::Response;
use crate::http::RouteMeta;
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

/// A composable HTTP route with an open splice point between `middleware` and `handle`.
pub struct Route<SOut, SIn> {
    pub method: Method,
    pub path: String,
    pub middleware: Middleware<SOut, SIn>,
    pub handle: Handler<SIn>,
    pub metadata: RouteMeta,
}

impl<S> Route<S, S>
where
    S: Send + Sync + 'static,
{
    pub fn of_handler(method: Method, path: impl Into<String>, handle: Handler<S>) -> Self {
        Self {
            method,
            path: path.into(),
            middleware: Middleware::identity(),
            handle,
            metadata: RouteMeta::default(),
        }
    }
}

impl<SOut, SIn> Route<SOut, SIn>
where
    SOut: Send + Sync + 'static,
    SIn: Send + Sync + 'static,
{
    pub fn new(
        method: Method,
        path: impl Into<String>,
        middleware: Middleware<SOut, SIn>,
        handle: Handler<SIn>,
    ) -> Self {
        Self {
            method,
            path: path.into(),
            middleware,
            handle,
            metadata: RouteMeta::default(),
        }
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

    /// Wraps this route with an outer `Middleware<SNew, SOut>` running before `self.middleware`.
    pub fn with_middleware<SNew>(self, mw: Middleware<SNew, SOut>) -> Route<SNew, SIn>
    where
        SNew: Send + Sync + 'static,
    {
        let metadata = mw.apply_meta(self.metadata);
        Route {
            method: self.method,
            path: self.path,
            middleware: mw.and_then(self.middleware),
            handle: self.handle,
            metadata,
        }
    }

    /// Wraps `self.handle` with an inner `Middleware<SIn, SIn>` running after `self.middleware`.
    pub fn with_after_validation(mut self, mw: Middleware<SIn, SIn>) -> Self {
        self.handle = mw.apply(self.handle);
        self.metadata = mw.apply_meta(self.metadata);
        self
    }

    /// Compiles this route into a type-erased `Handler<SOut>`.
    pub fn to_handler(&self) -> Handler<SOut> {
        self.middleware.apply(self.handle.clone())
    }

    /// Seals `middleware` into `handle` so the route has uniform state `SOut`.
    pub fn seal(self) -> Route<SOut, SOut> {
        let handle = self.middleware.apply(self.handle);
        Route {
            method: self.method,
            path: self.path,
            middleware: Middleware::identity(),
            handle,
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
        Fut: Future<Output = Option<Response>> + Send + 'static,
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
