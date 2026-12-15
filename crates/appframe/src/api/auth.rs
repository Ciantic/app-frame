//! Authentication middleware and authenticator trait.

use crate::api::ApiError;
use crate::api::BoxFuture;
use crate::api::Middleware;
use crate::api::Request;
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
                let session = authenticator.authenticate(&state, &req).await?;
                next(WithCtx::new(Auth(session), state), req).await
            })
        })
    })
    .with_meta(|mut meta| {
        meta.require_auth = true;
        meta
    })
}
