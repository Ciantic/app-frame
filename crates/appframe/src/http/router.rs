//! `matchit`-backed HTTP router compiled from an [`api::Router`].

use crate::api::Handler;
use crate::api::Method;
use crate::api::Request;
use crate::api::Response;
use crate::api::Router;
use crate::api::StatusCode;
use crate::http::error_to_response;
use std::collections::HashMap;

/// Compiled HTTP router ready for in-process dispatch or serving over Hyper.
pub struct CompiledRouter<S> {
    by_method: HashMap<Method, matchit::Router<usize>>,
    all_paths: matchit::Router<()>,
    handlers: Vec<Handler<S>>,
}

impl<S> CompiledRouter<S>
where
    S: Send + Sync + 'static,
{
    /// Compiles HTTP-bound routes from `router` into a `matchit` radix tree.
    pub fn from_router(router: &Router<S>) -> Self {
        let mut by_method: HashMap<Method, matchit::Router<usize>> = HashMap::new();
        let mut all_paths: matchit::Router<()> = matchit::Router::new();
        let mut handlers = Vec::new();

        for route in router.routes() {
            let Some(endpoint) = &route.http else {
                continue;
            };
            let Some(handler) = route.try_to_handler() else {
                continue;
            };
            let idx = handlers.len();
            let tree = by_method.entry(endpoint.method.clone()).or_default();
            tree.insert(endpoint.path.clone(), idx)
                .unwrap_or_else(|error| {
                    panic!(
                        "invalid route `{}` {}: {error}",
                        endpoint.method, endpoint.path
                    )
                });
            let _ = all_paths.insert(endpoint.path.clone(), ());
            handlers.push(handler);
        }

        Self {
            by_method,
            all_paths,
            handlers,
        }
    }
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
            return match handler(state.clone(), req).await {
                Ok(res) => res,
                Err(err) => error_to_response(err),
            };
        }

        if self.all_paths.at(&req.path).is_ok() {
            Response::empty(StatusCode::METHOD_NOT_ALLOWED)
        } else {
            Response::empty(StatusCode::NOT_FOUND)
        }
    }
}
