//! Composable `Router<S>` and `matchit`-backed `CompiledRouter<S>`.

use crate::http::Handler;
use crate::http::IntoRoute;
use crate::http::Method;
use crate::http::Middleware;
use crate::http::Request;
use crate::http::Response;
use crate::http::Route;
use crate::http::StatusCode;
use std::collections::HashMap;

/// A composable group of sealed routes sharing state type `S`.
pub struct Router<S> {
    routes: Vec<Route<S, S>>,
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

    /// Compiles routes into a `matchit` radix tree for fast request dispatch.
    pub fn compile(self) -> CompiledRouter<S> {
        let mut by_method: HashMap<Method, matchit::Router<usize>> = HashMap::new();
        let mut all_paths: matchit::Router<()> = matchit::Router::new();
        let mut handlers = Vec::with_capacity(self.routes.len());

        for (idx, route) in self.routes.into_iter().enumerate() {
            let tree = by_method.entry(route.method.clone()).or_default();
            tree.insert(route.path.clone(), idx)
                .unwrap_or_else(|error| {
                    panic!("invalid route `{}` {}: {error}", route.method, route.path)
                });
            let _ = all_paths.insert(route.path.clone(), ());
            handlers.push(route.to_handler());
        }

        CompiledRouter {
            by_method,
            all_paths,
            handlers,
        }
    }
}

/// Compiled router ready for in-process dispatch or serving over HTTP.
pub struct CompiledRouter<S> {
    by_method: HashMap<Method, matchit::Router<usize>>,
    all_paths: matchit::Router<()>,
    handlers: Vec<Handler<S>>,
}

impl<S> CompiledRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    pub async fn call(&self, state: &S, mut req: Request) -> Response {
        if let Some(tree) = self.by_method.get(&req.method)
            && let Ok(matched) = tree.at(&req.path)
        {
            req.path_params = matched
                .params
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            let handler = &self.handlers[*matched.value];
            return handler(state.clone(), req).await;
        }

        if self.all_paths.at(&req.path).is_ok() {
            Response::empty(StatusCode::METHOD_NOT_ALLOWED)
        } else {
            Response::empty(StatusCode::NOT_FOUND)
        }
    }
}
