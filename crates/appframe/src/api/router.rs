//! Composable transport-agnostic `Router<S>`.

use crate::api::IntoRoute;
use crate::api::Middleware;
use crate::api::Route;

/// A composable group of sealed routes sharing state type `S`.
pub struct Router<S> {
    routes: Vec<Route<S, S>>,
}

impl<S> Clone for Router<S> {
    fn clone(&self) -> Self {
        Self {
            routes: self.routes.clone(),
        }
    }
}

impl<S> Default for Router<S>
where
    S: Send + Sync + 'static,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<S> Router<S>
where
    S: Send + Sync + 'static,
{
    pub fn new() -> Self {
        Self { routes: Vec::new() }
    }

    pub fn add_route<R, M>(mut self, route: R) -> Self
    where
        R: IntoRoute<S, M>,
    {
        self.routes.push(route.into_route());
        self
    }

    pub fn add_routes<I, R, M>(mut self, routes: I) -> Self
    where
        I: IntoIterator<Item = R>,
        R: IntoRoute<S, M>,
    {
        for route in routes {
            self.routes.push(route.into_route());
        }
        self
    }

    /// Applies an outer `Middleware<S, S>` to all currently registered routes.
    pub fn use_middleware(mut self, mw: Middleware<S, S>) -> Self {
        self.routes = self
            .routes
            .into_iter()
            .map(|route| route.with_middleware(mw.clone()))
            .collect();
        self
    }

    /// Applies a state-transforming `Middleware<SOut, S>` to all currently registered routes.
    pub fn with_middleware<SOut>(self, mw: Middleware<SOut, S>) -> Router<SOut>
    where
        SOut: Send + Sync + 'static,
    {
        Router {
            routes: self
                .routes
                .into_iter()
                .map(|route| route.with_middleware(mw.clone()).seal())
                .collect(),
        }
    }

    /// Mounts a child `Router<SIn>` onto `self`, wrapped with `mw`.
    pub fn scope<SIn>(mut self, mw: Middleware<S, SIn>, inner: Router<SIn>) -> Self
    where
        SIn: Send + Sync + 'static,
    {
        for route in inner.routes {
            self.routes.push(route.with_middleware(mw.clone()).seal());
        }
        self
    }

    pub fn routes(&self) -> &[Route<S, S>] {
        &self.routes
    }
}
