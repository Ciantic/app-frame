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
    const DATABASE_SLOT: Option<&'static str> = None;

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
    let auth_rpc = Arc::new(authenticator);
    let auth_stream = auth_rpc.clone();
    Middleware::from_fns(
        move |next| {
            let authenticator = auth_rpc.clone();
            Arc::new(move |state: S, req: Request| {
                let authenticator = authenticator.clone();
                let next = next.clone();
                Box::pin(async move {
                    let session = authenticator.authenticate(&state, &req).await?;
                    next(WithCtx::new(Auth(session), state), req).await
                })
            })
        },
        move |next| {
            let authenticator = auth_stream.clone();
            Arc::new(move |state: S, req: Request, stream_ctx| {
                let authenticator = authenticator.clone();
                let next = next.clone();
                Box::pin(async move {
                    let session = authenticator.authenticate(&state, &req).await?;
                    next(WithCtx::new(Auth(session), state), req, stream_ctx).await
                })
            })
        },
    )
    .with_meta(|mut meta| {
        meta.require_auth = true;
        meta.database_slots.extend(A::DATABASE_SLOT);
        meta
    })
}
