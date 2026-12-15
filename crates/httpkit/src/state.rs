//! Typed application state, context layering, and compile-time dependency extraction.

use crate::Session;
use std::marker::PhantomData;

/// Index marker for a field directly on the root application state.
pub struct Root;

/// Index marker for the application state itself.
pub struct SelfIdx;

/// Index marker for the outermost `WithCtx` layer.
pub struct Here;

/// Index marker for an authenticated session inside `WithCtx<Auth<Sess>, S>`.
pub struct AuthIdx;

/// Index marker for walking into the inner state of a `WithCtx` layer.
pub struct There<N>(PhantomData<N>);

/// Extracts a dependency `D` from state `S` at compile-time index `Idx`.
pub trait FromState<D, Idx = Root> {
    fn from_state(&self) -> &D;
}

/// Replaces a dependency `D` inside state `S` at compile-time index `Idx`.
pub trait SetState<D, Idx = Root> {
    fn set_state(&mut self, value: D);
}

/// Extends an application state `S` with a per-request context value `E`.
#[derive(Debug, Clone)]
pub struct WithCtx<E, S> {
    pub ctx: E,
    pub inner: S,
}

impl<E, S> WithCtx<E, S> {
    pub fn new(ctx: E, inner: S) -> Self {
        Self { ctx, inner }
    }
}

impl<E, S> FromState<E, Here> for WithCtx<E, S> {
    fn from_state(&self) -> &E {
        &self.ctx
    }
}

impl<E, S, D, N> FromState<D, There<N>> for WithCtx<E, S>
where
    S: FromState<D, N>,
{
    fn from_state(&self) -> &D {
        self.inner.from_state()
    }
}

impl<E, S> SetState<E, Here> for WithCtx<E, S> {
    fn set_state(&mut self, value: E) {
        self.ctx = value;
    }
}

impl<E, S, D, N> SetState<D, There<N>> for WithCtx<E, S>
where
    S: SetState<D, N>,
{
    fn set_state(&mut self, value: D) {
        self.inner.set_state(value);
    }
}

/// Wrapper for an authenticated session attached by `authenticate` middleware.
#[derive(Debug, Clone)]
pub struct Auth<Sess>(pub Sess);

impl<Sess, S> FromState<Sess, AuthIdx> for WithCtx<Auth<Sess>, S> {
    fn from_state(&self) -> &Sess {
        &self.ctx.0
    }
}

/// Proof that state `S` carries an authenticated `Session`.
pub trait HasSession {
    type Session: Session;

    fn session(&self) -> &Self::Session;
}

impl<Sess: Session, S> HasSession for WithCtx<Auth<Sess>, S> {
    type Session = Sess;

    fn session(&self) -> &Self::Session {
        &self.ctx.0
    }
}

impl<I, S: HasSession> HasSession for WithCtx<crate::Validated<I>, S> {
    type Session = S::Session;

    fn session(&self) -> &Self::Session {
        self.inner.session()
    }
}

/// Proof that state `S` carries an authenticated value `Auth<Self::Auth>`.
pub trait HasAuth {
    type Auth;

    fn auth(&self) -> &Self::Auth;
}

impl<Sess, S> HasAuth for WithCtx<Auth<Sess>, S> {
    type Auth = Sess;

    fn auth(&self) -> &Self::Auth {
        &self.ctx.0
    }
}

impl<I, S: HasAuth> HasAuth for WithCtx<crate::Validated<I>, S> {
    type Auth = S::Auth;

    fn auth(&self) -> &Self::Auth {
        self.inner.auth()
    }
}
