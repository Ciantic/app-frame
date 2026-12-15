//! Authentication and global permission middlewares.

use crate::http::ApiError;
use crate::http::BoxFuture;
use crate::http::Middleware;
use crate::http::Request;
use crate::state::Auth;
use crate::state::WithCtx;
use std::sync::Arc;

/// Authenticates an incoming `Request` using state `S` and produces a session value.
pub trait Authenticator<S>: Clone + Send + Sync + 'static {
    type Session: Clone + Send + Sync + 'static;

    fn authenticate<'a>(
        &'a self,
        state: &'a S,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>>;
}

/// Builds a state-enriching authentication middleware that attaches `Auth<A::Session>` to `S`.
pub fn authenticate<S, A>(authenticator: A) -> Middleware<S, WithCtx<Auth<A::Session>, S>>
where
    S: Send + Sync + 'static,
    A: Authenticator<S>,
{
    let authenticator = Arc::new(authenticator);
    Middleware::from_fn(move |next| {
        let authenticator = authenticator.clone();
        Arc::new(move |state: S, req: Request| {
            let authenticator = authenticator.clone();
            let next = next.clone();
            Box::pin(async move {
                match authenticator.authenticate(&state, &req).await {
                    Ok(session) => next(WithCtx::new(Auth(session), state), req).await,
                    Err(error) => error.into_response(),
                }
            })
        })
    })
    .with_meta(|mut meta| {
        meta.require_auth = true;
        meta
    })
}
