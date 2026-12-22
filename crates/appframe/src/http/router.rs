//! `matchit`-backed HTTP router compiled from an [`api::Router`].

use crate::api::ApiError;
use crate::api::ApiResult;
use crate::api::Handler;
use crate::api::Method;
use crate::api::Request;
use crate::api::Response;
use crate::api::Router;
use crate::api::StatusCode;
use crate::http::error_to_response;
use crate::state::DatabaseState;
use std::collections::HashMap;

/// Compiled HTTP router ready for in-process dispatch or serving over Hyper.
pub struct CompiledRouter<S> {
    by_method: HashMap<Method, matchit::Router<usize>>,
    all_paths: matchit::Router<()>,
    handlers: Vec<Handler<S>>,
    transaction_slots: Vec<Option<Vec<&'static str>>>,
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
        let mut transaction_slots = Vec::new();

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
            let meta = &route.metadata;
            transaction_slots.push(
                (meta.batchable && meta.transactional && !meta.database_slots.is_empty())
                    .then(|| meta.database_slots.clone()),
            );
            handlers.push(handler);
        }

        Self {
            by_method,
            all_paths,
            handlers,
            transaction_slots,
        }
    }
}

impl<S> CompiledRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    pub async fn call_transaction(
        &self,
        state: &S,
        requests: Vec<Request>,
    ) -> ApiResult<Vec<Response>>
    where
        S: DatabaseState,
    {
        let mut slot = None;
        let mut batch = Vec::with_capacity(requests.len());
        for mut request in requests {
            let index = self.resolve(&mut request).ok_or(ApiError::NotFound)?;
            let slots = self.transaction_slots[index].as_ref().ok_or_else(|| {
                ApiError::bad_request("route cannot participate in a transaction")
            })?;
            for &current in slots {
                if slot
                    .replace(current)
                    .is_some_and(|previous| previous != current)
                {
                    return Err(ApiError::bad_request(
                        "transaction spans multiple database slots",
                    ));
                }
            }
            batch.push((&self.handlers[index], request));
        }
        let slot = slot.ok_or_else(|| ApiError::bad_request("empty transaction"))?;
        state
            .clone()
            .transaction(slot, |tx| async move {
                let mut responses = Vec::with_capacity(batch.len());
                for (handler, request) in batch {
                    let response = handler(tx.clone(), request).await?;
                    if !response.status.is_success() {
                        return Err(ApiError::conflict(format!(
                            "transaction aborted by {}",
                            response.status
                        )));
                    }
                    responses.push(response);
                }
                Ok(responses)
            })
            .await
    }

    fn resolve(&self, req: &mut Request) -> Option<usize> {
        if let Some(tree) = self.by_method.get(&req.method)
            && let Ok(matched) = tree.at(&req.path)
        {
            req.path_params = matched
                .params
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            return Some(*matched.value);
        }
        None
    }

    pub async fn call(&self, state: &S, mut req: Request) -> Response {
        if let Some(index) = self.resolve(&mut req) {
            let handler = &self.handlers[index];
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
